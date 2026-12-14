//! Vendors.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgRow;
use sqlx::{FromRow, Row};

use super::db_time::{at, at_opt};
use super::{Result, Store};

/// A company whose API serves models.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Vendor {
    pub id: String,
    pub display_name: String,
    /// Where the weekly scan starts for a vendor with no page there yet.
    pub sites: Vec<String>,
    pub currency: String,
    /// A vendor switched off is not read, and not published.
    pub enabled: bool,
    /// An administrator's word that its pages list all of its models.
    pub complete: bool,
    /// Whether every active page was read without failure at the last check. The catalogue says
    /// a vendor is complete only then.
    pub read_complete: bool,
    pub checked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A vendor as an administrator adds or changes it.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct VendorInput {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub sites: Vec<String>,
    #[serde(default = "usd")]
    pub currency: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub complete: bool,
}

fn usd() -> String {
    "USD".to_owned()
}

fn yes() -> bool {
    true
}

impl FromRow<'_, PgRow> for Vendor {
    fn from_row(row: &PgRow) -> sqlx::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            display_name: row.try_get("display_name")?,
            sites: row.try_get("sites")?,
            currency: row.try_get("currency")?,
            enabled: row.try_get("enabled")?,
            complete: row.try_get("complete")?,
            read_complete: row.try_get("read_complete")?,
            checked_at: at_opt(row, "checked_at")?,
            created_at: at(row, "created_at")?,
            updated_at: at(row, "updated_at")?,
        })
    }
}

impl Store {
    pub async fn vendors(&self) -> Result<Vec<Vendor>> {
        sqlx::query_as("SELECT * FROM vendors ORDER BY id").fetch_all(self.pool()).await
    }

    pub async fn vendor(&self, id: &str) -> Result<Option<Vendor>> {
        sqlx::query_as("SELECT * FROM vendors WHERE id = $1").bind(id).fetch_optional(self.pool()).await
    }

    /// Creates a vendor; `None` when the id is taken.
    pub async fn vendor_create(&self, v: &VendorInput) -> Result<Option<Vendor>> {
        sqlx::query_as(
            "INSERT INTO vendors (id, display_name, sites, currency, enabled, complete)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (id) DO NOTHING RETURNING *",
        )
        .bind(&v.id)
        .bind(&v.display_name)
        .bind(&v.sites)
        .bind(&v.currency)
        .bind(v.enabled)
        .bind(v.complete)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn vendor_update(&self, id: &str, v: &VendorInput) -> Result<Option<Vendor>> {
        sqlx::query_as(
            "UPDATE vendors SET display_name = $2, sites = $3, currency = $4, enabled = $5, complete = $6,
                 updated_at = now()
             WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(&v.display_name)
        .bind(&v.sites)
        .bind(&v.currency)
        .bind(v.enabled)
        .bind(v.complete)
        .fetch_optional(self.pool())
        .await
    }

    /// Adds a site to a vendor that does not have it; `false` when there is no such vendor or it
    /// has the site already.
    pub async fn vendor_site_add(&self, id: &str, url: &str) -> Result<bool> {
        let added = sqlx::query(
            "UPDATE vendors SET sites = array_append(sites, $2), updated_at = now()
             WHERE id = $1 AND NOT ($2 = ANY(sites))",
        )
        .bind(id)
        .bind(url)
        .execute(self.pool())
        .await?;
        Ok(added.rows_affected() > 0)
    }

    pub async fn vendor_delete(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query("DELETE FROM vendors WHERE id = $1").bind(id).execute(self.pool()).await?.rows_affected() > 0)
    }
}
