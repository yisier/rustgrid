//! Live MySQL/MariaDB spatial decoding test. Ignored by default: set `RUSTGRID_MYSQL_*` (see
//! `live_mysql.rs`) and run `cargo test -p rustgrid-mysql --test live_spatial -- --ignored`.

use std::collections::BTreeMap;

use rustgrid_core::spatial::parse_wkt;
use rustgrid_core::{CellValue, ConnectionConfig, Driver, DriverId, PageRequest};

fn config() -> ConnectionConfig {
    let host = std::env::var("RUSTGRID_MYSQL_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port = std::env::var("RUSTGRID_MYSQL_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(3306);
    let username = std::env::var("RUSTGRID_MYSQL_USER").unwrap_or_else(|_| "root".to_string());
    let password = std::env::var("RUSTGRID_MYSQL_PASSWORD").ok();
    let database =
        Some(std::env::var("RUSTGRID_MYSQL_DATABASE").unwrap_or_else(|_| "test".to_string()));

    ConnectionConfig {
        driver: DriverId::new("mysql"),
        host,
        port,
        username,
        password,
        database,
        options: BTreeMap::new(),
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
#[ignore = "requires a live MySQL/MariaDB server (RUSTGRID_MYSQL_*)"]
async fn decodes_spatial_columns_as_wkt() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "test".to_string());
    let connection = rustgrid_mysql::MysqlDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let table = "rustgrid_live_spatial_geom";
    let _ = connection
        .execute_query(Some(&database), &format!("DROP TABLE IF EXISTS {table}"))
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE TABLE {table} (id INT PRIMARY KEY, g GEOMETRY NOT NULL, p POINT NULL)"
            ),
        )
        .await
        .expect("create table");
    let cases = [
        ("POINT(116.3974 39.9087)", "POINT(1 2)"),
        ("LINESTRING(0 0,1 1,2 0)", "POINT(2 3)"),
        (
            "POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1))",
            "POINT(3 3)",
        ),
        ("MULTIPOINT(1 2,3 4)", "POINT(4 4)"),
        ("MULTILINESTRING((0 0,1 1),(2 2,3 3))", "POINT(5 5)"),
        (
            "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),((2 2,3 2,3 3,2 2)))",
            "POINT(6 6)",
        ),
        (
            "GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))",
            "POINT(7 7)",
        ),
    ];
    for (index, (geom, point)) in cases.iter().enumerate() {
        let id = index + 1;
        connection
            .execute_query(
                Some(&database),
                &format!(
                    "INSERT INTO {table} VALUES ({id}, ST_GeomFromText('{geom}'), ST_GeomFromText('{point}'))"
                ),
            )
            .await
            .expect("insert geometry");
    }
    connection
        .execute_query(
            Some(&database),
            &format!("INSERT INTO {table} VALUES (8, ST_GeomFromText('POINT(8 8)'), NULL)"),
        )
        .await
        .expect("insert null point");

    // Table grid path (binary protocol): every geometry family decodes to WKT and NULL stays NULL.
    let page = connection
        .fetch_page(&database, table, PageRequest::new(0, 100))
        .await
        .expect("fetch page");
    assert_eq!(page.rows.len(), 8);
    assert!(page.columns.iter().any(|column| column.name == "g"));
    for (index, (geom, point)) in cases.iter().enumerate() {
        let row = &page.rows[index];
        assert_geometry(&row[1], geom, None);
        assert_geometry(&row[2], point, None);
    }
    assert!(matches!(page.rows[7][2], CellValue::Null));

    // Query editor path (text protocol through the raw-SQL row decoder).
    let result = connection
        .execute_query(
            Some(&database),
            &format!("SELECT id, g, p FROM {table} ORDER BY id"),
        )
        .await
        .expect("select geometry");
    assert_eq!(result.rows.len(), 8);
    for (index, (geom, point)) in cases.iter().enumerate() {
        let row = &result.rows[index];
        assert_geometry(&row[1], geom, None);
        assert_geometry(&row[2], point, None);
    }

    let _ = connection
        .execute_query(Some(&database), &format!("DROP TABLE IF EXISTS {table}"))
        .await;
    connection.close().await.expect("close");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a live MySQL 8 / MariaDB 10.2+ (RUSTGRID_MYSQL_*)"]
async fn decodes_spatial_srid() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "test".to_string());
    let connection = rustgrid_mysql::MysqlDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let table = "rustgrid_live_spatial_srid";
    let _ = connection
        .execute_query(Some(&database), &format!("DROP TABLE IF EXISTS {table}"))
        .await;
    // MySQL 5.7 and older MariaDB do not accept an SRID argument / attribute; skip them there.
    let created = connection
        .execute_query(
            Some(&database),
            &format!("CREATE TABLE {table} (id INT PRIMARY KEY, g GEOMETRY SRID 4326 NOT NULL)"),
        )
        .await
        .is_ok();
    if !created {
        let _ = connection
            .execute_query(
                Some(&database),
                &format!("CREATE TABLE {table} (id INT PRIMARY KEY, g GEOMETRY NOT NULL)"),
            )
            .await;
    }
    let inserted = connection
        .execute_query(
            Some(&database),
            &format!(
                "INSERT INTO {table} VALUES (1, ST_GeomFromText('POINT(39.9042 116.4074)', 4326))"
            ),
        )
        .await
        .is_ok();
    if !inserted {
        // Older server without ST_GeomFromText(wkt, srid): nothing to verify.
        let _ = connection
            .execute_query(Some(&database), &format!("DROP TABLE IF EXISTS {table}"))
            .await;
        connection.close().await.expect("close");
        return;
    }
    let page = connection
        .fetch_page(&database, table, PageRequest::new(0, 10))
        .await
        .expect("fetch page");
    let check_point = |cell: &CellValue| {
        let (wkt, srid) = cell.as_geometry().expect("decoded geometry with SRID");
        assert_eq!(srid, Some(4326));
        let geometry = parse_wkt(wkt).unwrap();
        match geometry.kind {
            rustgrid_core::spatial::GeometryKind::Point(Some(coord)) => {
                let lon_lat = (coord.x - 116.4074).abs() < 1e-9 && (coord.y - 39.9042).abs() < 1e-9;
                let lat_lon = (coord.x - 39.9042).abs() < 1e-9 && (coord.y - 116.4074).abs() < 1e-9;
                assert!(lon_lat || lat_lon, "unexpected point coordinates: {wkt}");
            }
            other => panic!("expected a POINT, got {other:?}"),
        }
    };
    check_point(&page.rows[0][1]);

    let result = connection
        .execute_query(Some(&database), &format!("SELECT g FROM {table}"))
        .await
        .expect("select geometry");
    check_point(&result.rows[0][0]);

    let _ = connection
        .execute_query(Some(&database), &format!("DROP TABLE IF EXISTS {table}"))
        .await;
    connection.close().await.expect("close");
}
