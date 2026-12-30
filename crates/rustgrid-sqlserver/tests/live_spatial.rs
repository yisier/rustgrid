//! Live SQL Server spatial decoding test. Ignored by default: set `RUSTGRID_SQLSERVER_*` (see
//! `live_sqlserver.rs`) and run `cargo test -p rustgrid-sqlserver --test live_spatial -- --ignored`.

use rustgrid_core::spatial::parse_wkt;
use rustgrid_core::{CellValue, ConnectionConfig, Driver, DriverId, PageRequest};

fn env(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

fn config(database: &str) -> ConnectionConfig {
    ConnectionConfig {
        driver: DriverId::new("sqlserver"),
        host: env("RUSTGRID_SQLSERVER_HOST", "localhost"),
        port: env("RUSTGRID_SQLSERVER_PORT", "1433")
            .parse()
            .expect("RUSTGRID_SQLSERVER_PORT must be a number"),
        username: env("RUSTGRID_SQLSERVER_USER", "sa"),
        password: Some(env("RUSTGRID_SQLSERVER_PASSWORD", "")),
        database: Some(database.to_string()),
        options: Default::default(),
        settings: Default::default(),
    }
}

fn assert_geometry(cell: &CellValue, expected_wkt: &str, expected_srid: Option<u32>) {
    let (wkt, srid) = cell.as_geometry().expect("cell should be decoded geometry");
    assert_eq!(srid, expected_srid, "SRID mismatch for {wkt}");
    let expected = parse_wkt(expected_wkt).expect("valid expected WKT");
    let actual = parse_wkt(wkt).unwrap_or_else(|| panic!("decoded WKT does not parse: {wkt}"));
    assert_eq!(actual.kind, expected.kind, "geometry mismatch: {wkt}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn decodes_sqlserver_geometry_and_geography_as_wkt() {
    let database = env("RUSTGRID_SQLSERVER_DATABASE", "rustgrid_live");
    let admin = rustgrid_sqlserver::SqlServerDriver::new()
        .connect(&config("master"))
        .await
        .expect("connect master");
    admin
        .execute_query(
            None,
            &format!("IF DB_ID(N'{database}') IS NULL CREATE DATABASE [{database}]"),
        )
        .await
        .expect("create scratch database");
    let connection = rustgrid_sqlserver::SqlServerDriver::new()
        .connect(&config(&database))
        .await
        .expect("connect");
    let _ = connection
        .execute_query(
            None,
            "IF OBJECT_ID(N'dbo.rustgrid_live_spatial', N'U') IS NOT NULL \
             DROP TABLE dbo.rustgrid_live_spatial",
        )
        .await;
    connection
        .execute_query(
            None,
            "CREATE TABLE dbo.rustgrid_live_spatial (\
                id int PRIMARY KEY, \
                geom geometry NULL, \
                geog geography NULL, \
                note nvarchar(30))",
        )
        .await
        .expect("create table");
    let rows = [
        (1, "POINT(116.3974 39.9087)", "POINT(121.49 31.24)", "point"),
        (
            2,
            "LINESTRING(0 0,1 1,2 0)",
            "POLYGON((0 0,0 4,4 4,4 0,0 0))",
            "line",
        ),
        (
            3,
            "POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1))",
            "",
            "polygon",
        ),
        (4, "MULTIPOINT((1 2),(3 4))", "", "multipoint"),
        (5, "MULTILINESTRING((0 0,1 1),(2 2,3 3))", "", "multiline"),
        (
            6,
            "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),((2 2,3 2,3 3,2 2)))",
            "",
            "multipolygon",
        ),
        (
            7,
            "GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))",
            "",
            "collection",
        ),
        (8, "POINT (1 2 3)", "", "pointz"),
    ];
    for (id, geom, geog, note) in rows {
        let geom_sql = if geom.is_empty() {
            "NULL".to_string()
        } else {
            format!("geometry::STGeomFromText('{geom}', 4326)")
        };
        let geog_sql = if geog.is_empty() {
            "NULL".to_string()
        } else {
            format!("geography::STGeomFromText('{geog}', 4326)")
        };
        connection
            .execute_query(
                None,
                &format!(
                    "INSERT INTO dbo.rustgrid_live_spatial VALUES ({id}, {geom_sql}, {geog_sql}, N'{note}')"
                ),
            )
            .await
            .expect("insert geometry");
    }
    connection
        .execute_query(
            None,
            "INSERT INTO dbo.rustgrid_live_spatial VALUES (9, NULL, NULL, N'null')",
        )
        .await
        .expect("insert null");
    connection
        .execute_query(
            None,
            "CREATE SPATIAL INDEX ix_rustgrid_live_spatial_geom ON dbo.rustgrid_live_spatial(geom) WITH (BOUNDING_BOX = (-10, -10, 200, 200))",
        )
        .await
        .ok();

    let page = connection
        .fetch_page(
            &database,
            "dbo.rustgrid_live_spatial",
            PageRequest::new(0, 100),
        )
        .await
        .expect("fetch page");
    assert_eq!(page.rows.len(), 9);
    let expected = [
        ("POINT(116.3974 39.9087)", Some(4326)),
        ("LINESTRING(0 0,1 1,2 0)", Some(4326)),
        (
            "POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1))",
            Some(4326),
        ),
        ("MULTIPOINT((1 2),(3 4))", Some(4326)),
        ("MULTILINESTRING((0 0,1 1),(2 2,3 3))", Some(4326)),
        (
            "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),((2 2,3 2,3 3,2 2)))",
            Some(4326),
        ),
        (
            "GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))",
            Some(4326),
        ),
        ("POINT Z (1 2 3)", Some(4326)),
    ];
    for (index, (wkt, srid)) in expected.iter().enumerate() {
        assert_geometry(&page.rows[index][1], wkt, *srid);
    }
    assert!(matches!(page.rows[8][1], CellValue::Null));
    assert_geometry(&page.rows[0][2], "POINT(121.49 31.24)", Some(4326));
    let (geog_wkt, _) = page.rows[1][2]
        .as_geometry()
        .expect("geography polygon should decode");
    assert_eq!(parse_wkt(geog_wkt).unwrap().type_name(), "POLYGON");

    // Query editor path: UDT columns are decoded via the described column type.
    let result = connection
        .execute_query(
            None,
            "SELECT id, geom, geog FROM dbo.rustgrid_live_spatial ORDER BY id",
        )
        .await
        .expect("select geometry");
    assert_eq!(result.rows.len(), 9);
    for (index, (wkt, srid)) in expected.iter().enumerate() {
        assert_geometry(&result.rows[index][1], wkt, *srid);
    }
    assert_geometry(&result.rows[0][2], "POINT(121.49 31.24)", Some(4326));
    assert!(matches!(result.rows[8][1], CellValue::Null));

    let _ = connection
        .execute_query(
            None,
            "IF OBJECT_ID(N'dbo.rustgrid_live_spatial', N'U') IS NOT NULL \
             DROP TABLE dbo.rustgrid_live_spatial",
        )
        .await;
    connection.close().await.expect("close");
    admin.close().await.expect("close admin");
}
