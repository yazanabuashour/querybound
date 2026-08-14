use std::error::Error;
use std::io::{self, Write};

use querybound::{JsonDocument, Planner};

fn main() -> Result<(), Box<dyn Error>> {
    let planner = Planner::new(
        JsonDocument::new(
            include_bytes!("../catalog/v0/catalog.json"),
            "catalog/v0/catalog.json",
        ),
        JsonDocument::new(
            include_bytes!("../profiles/v0/clickhouse.json"),
            "profiles/v0/clickhouse.json",
        ),
        JsonDocument::new(
            include_bytes!("../policies/development-tenant-a.json"),
            "policies/development-tenant-a.json",
        ),
    )?;
    let prepared = planner.prepare(JsonDocument::new(
        include_bytes!("../examples/request.json"),
        "examples/request.json",
    ))?;

    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &prepared)?;
    writeln!(stdout)?;
    Ok(())
}
