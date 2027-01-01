.PHONY: help fmt fmt-check clippy test test-services openapi openapi-check api-types-check authz authz-check \
	ui-check ui-audit deny vendor-id vendor-check verify network images images-check up dev-up start-check down \
	logs smoke deploy-check

COMPOSE := docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.standalone.yml
DEV := $(COMPOSE) -f deploy/docker-compose.dev.yml
VERSION ?= 0.6.0
PROMTOOL := docker run --rm -v "$$PWD/deploy/prometheus:/prometheus-files:ro" --entrypoint promtool prom/prometheus:v3.15.0@sha256:efd719c99d83b060d9daefdcf00360461adf279f45ef5391f8d111892118753e
ACTIONLINT := docker run --rm -v "$$PWD:/repo:ro" -w /repo rhysd/actionlint:1.7.12@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667
SHELLCHECK := docker run --rm -v "$$PWD:/mnt:ro" -w /mnt koalaman/shellcheck:v0.11.0@sha256:61862eba1fcf09a484ebcc6feea46f1782532571a34ed51fedf90dd25f925a8d

help: ## This list
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | sed 's/:.*## /\t/'

# Not --all: that also formats the path dependencies, which are the vendored copies.
fmt: ## Format the Rust code
	cargo fmt

fmt-check:
	cargo fmt --check

clippy:
	cargo clippy --workspace --all-targets -- -D warnings

test-services: ## PostgreSQL (25435) and a browser (29150) for the tests
	scripts/test-services.sh

test: test-services ## Every test (TEST_ARGS=--no-fail-fast runs all when one fails)
	AGG_TEST_BROWSER_URL=$${AGG_TEST_BROWSER_URL:-http://127.0.0.1:29150} cargo test --workspace $(TEST_ARGS)

# Writes the OpenAPI document; a test fails when the committed copy is out of date.
openapi: ## The OpenAPI document, from the code, and the console's types, from the document
	UPDATE_OPENAPI=1 cargo test -q -p pacod-agg --lib openapi
	cd ui && npm run api:types

openapi-check: api-types-check ## Both are what the code says
	cargo test -q -p pacod-agg --lib openapi

# Apart, because it needs no Rust: "make test" compares the document with the code already.
api-types-check: ## The console's types are what the document says
	cd ui && npm run api:types >/dev/null
	git diff --exit-code -- ui/src/lib/api/schema.d.ts

authz: ## The console's permissions, from authz/agg.yaml
	cd ui && npm run authz:gen

authz-check:
	cd ui && npm run authz:gen >/dev/null
	git diff --exit-code -- ui/src/lib/authz.generated.ts

ui-check: ## The console: format, types, unit tests, build
	cd ui && npm ci --no-audit --no-fund && npm run lint && npm run check && npm test && npm run build

# The vendored pacod-id is a commit's, as its VERSION says.
vendor-id: ## pacod-id at its HEAD
	scripts/vendor-pacod-id.sh

vendor-check: ## The vendored copies are committed
	@git diff --quiet HEAD -- vendor ui/vendor || { echo "vendor/ differs from what is committed" >&2; exit 1; }

# Licences, banned crates, sources and advisories of the Rust dependencies (deny.toml).
# Needs cargo-deny: cargo install cargo-deny --locked. DENY_CHECKS=advisories runs that one alone.
deny: ## cargo deny
	cargo deny --locked check $(DENY_CHECKS)

# Reads the lock file only.
ui-audit: ## Published advisories against the console's packages that reach the image
	cd ui && npm audit --omit=dev --audit-level=high

# ui-check installs the packages the two after it generate with.
verify: fmt-check clippy test ui-check openapi-check authz-check deny vendor-check ## Every check before a commit

network: ## The shared networks (pacod-stack/docs/NETWORK.md); pacod-admin-net is internal
	@docker network inspect pacod-net >/dev/null 2>&1 || docker network create pacod-net >/dev/null
	@docker network inspect pacod-admin-net >/dev/null 2>&1 || docker network create --internal pacod-admin-net >/dev/null
	@test "$$(docker network inspect -f '{{.Internal}}' pacod-admin-net)" = true || { echo "pacod-admin-net must be internal"; exit 1; }

images: ## The server's, the scraper's, the browser's and the console's images
	docker build -f deploy/docker/rust.Dockerfile --target server --build-arg VERSION=$(VERSION) -t pacod-agg:$(VERSION) .
	docker build -f deploy/docker/rust.Dockerfile --target scraper --build-arg VERSION=$(VERSION) -t pacod-agg-scraper:$(VERSION) .
	docker build -f deploy/docker/browser.Dockerfile --build-arg VERSION=$(VERSION) --build-arg CHROMIUM_DAY=$$(date -u +%F) -t pacod-agg-browser:$(VERSION) .
	docker build -f deploy/docker/ui.Dockerfile --target ui --build-arg VERSION=$(VERSION) -t pacod-agg-console:$(VERSION) .

images-check: ## After "make images": none of them runs as root
	@for image in pacod-agg pacod-agg-scraper pacod-agg-browser pacod-agg-console; do \
		user="$$(docker image inspect --format '{{.Config.User}}' "$$image:$(VERSION)")" || exit 1; \
		case "$$user" in ""|0|0:*|root|root:*) echo "$$image:$(VERSION) runs as root" >&2; exit 1;; esac; \
		echo "$$image:$(VERSION) runs as $$user"; \
	done

up: network ## The aggregator with its own pacod-id, database, edge and monitoring
	$(COMPOSE) up -d --wait

dev-up: network ## From the working tree, with the mock vendor; docker-compose.dev.yml lists the ports
	$(DEV) up -d --build --wait

# Without the scraper: with it, a new stack scans the real vendors' sites at once. /readyz answers
# 200 once the database is migrated and pacod-id's feed has arrived.
start-check: network ## The server, the console and pacod-id start from their images and are ready
	$(DEV) up -d --build --wait pacod-aggregator agg-console
	curl -fsS --retry 30 --retry-delay 2 --retry-all-errors http://127.0.0.1:18150/readyz

down: ## Stop whatever of the above runs
	$(DEV) down

logs: ## The last lines of every service of the development stack
	$(DEV) logs --no-color --tail 200

smoke: ## End to end against the development stack, signing in through pacod-id
	cargo run -q -p pacod-agg-testkit --bin agg-smoke

# The app file names shared components it depends on, so it is valid only together with a file
# that defines them: the standalone file here, pacod-stack's in the full stack.
deploy-check: ## Rust versions, workflows, scripts, compose files, the edge, alert rules and their tests, dashboard
	@toolchain="$$(sed -n 's/^channel = "\(.*\)"$$/\1/p' rust-toolchain.toml)" && \
		image="$$(sed -n 's/^ARG RUST_IMAGE=.*-rust-\([0-9.]*\)-.*/\1/p' deploy/docker/rust.Dockerfile)" && \
		if [ -z "$$toolchain" ] || [ "$$toolchain" != "$$image" ]; then \
			echo "rust-toolchain.toml has '$$toolchain', rust.Dockerfile has '$$image'" >&2; exit 1; fi
	$(ACTIONLINT) -color
	$(SHELLCHECK) -x scripts/*.sh platform/postgres/*.sh
	$(COMPOSE) config -q
	$(DEV) config -q
	$(PROMTOOL) check rules /prometheus-files/rules/agg.rules.yml
	$(PROMTOOL) test rules /prometheus-files/tests/agg.rules.test.yml
	docker run --rm -v "$$PWD/deploy/caddy/Caddyfile:/etc/caddy/Caddyfile:ro" -v "$$PWD/platform/caddy:/etc/caddy/sites:ro" caddy:2.11.6-alpine@sha256:d44355d3c2149dc580ce2cac735955d1c08d3d00882c30489c241aa51a5c10d9 caddy validate --config /etc/caddy/Caddyfile
	python3 -c 'import json; json.load(open("deploy/grafana/dashboards/agg-overview.json"))'
