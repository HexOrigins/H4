//! Coverage against a real PostGIS. Every test builds its own database and login role, then drops them.
//! Expected results are those of `tests/integration/test_postgis_geo.py`.
use h4_adapters::{Coverage, CoverageUnavailable};
use h4_core::Product;
use h4_geo::Point;
use std::{
    env, fs,
    path::Path,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::runtime::Runtime;
use tokio_postgres::{Client, Config, NoTls};

const ADMIN_URL: &str = "postgresql://h4_admin:h4_local_dev_only@127.0.0.1:55432/postgres";
const BOTH: [Product; 2] = [Product::Bhive, Product::Recon];
/// Migrations create cluster-wide roles, so only one test sets up at a time.
static SETUP: Mutex<()> = Mutex::new(());
static DATABASES: AtomicU32 = AtomicU32::new(0);

struct Sql {
    runtime: Runtime,
    client: Client,
}
impl Sql {
    fn connect(config: &Config) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = runtime.block_on(async {
            let (client, connection) = config.connect(NoTls).await.expect("PostGIS is required");
            tokio::spawn(connection);
            client
        });
        Self { runtime, client }
    }
    fn run(&self, sql: &str) {
        self.runtime
            .block_on(self.client.batch_execute(sql))
            .unwrap();
    }
}

/// A migrated database with a login role that may only switch to the listed runtime roles.
struct Database {
    admin: Sql,
    owner: Option<Sql>,
    name: String,
    config: Config,
}
impl Database {
    fn new(member_of: &[Product]) -> Self {
        let _guard = SETUP.lock().unwrap_or_else(PoisonError::into_inner);
        let url = env::var("H4_TEST_ADMIN_URL").unwrap_or_else(|_| ADMIN_URL.into());
        let admin_config: Config = url.parse().unwrap();
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!(
            "h4_cov_{}_{}_{unique}",
            std::process::id(),
            DATABASES.fetch_add(1, Ordering::Relaxed)
        );
        let admin = Sql::connect(&admin_config);
        admin.run(&format!("create database {name}"));
        let mut config = admin_config.clone();
        config.dbname(&name).user(&name).password(&name);
        let mut database = Self {
            admin,
            owner: None,
            name: name.clone(),
            config,
        };
        database.admin.run(&format!(
            "alter database {name} set search_path = public, extensions"
        ));
        let owner = Sql::connect(admin_config.clone().dbname(&name));
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        owner
            .run(&fs::read_to_string(root.join("tests/sql/bootstrap_supabase_roles.sql")).unwrap());
        owner.run(&fs::read_to_string(root.join("tests/sql/auth_tables.sql")).unwrap());
        let mut migrations: Vec<_> = fs::read_dir(root.join("supabase/migrations"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "sql"))
            .collect();
        migrations.sort();
        for path in migrations {
            owner.run(&fs::read_to_string(path).unwrap());
        }
        database.owner = Some(owner);
        database.admin.run(&format!(
            "create role {name} login noinherit password '{name}'"
        ));
        for product in member_of {
            let role = format!("h4_{}_runtime", product.as_str().to_lowercase());
            database.admin.run(&format!("grant {role} to {name}"));
        }
        database
    }
    fn owner(&self) -> &Sql {
        self.owner.as_ref().unwrap()
    }
    fn coverage(&self, product: Product) -> Coverage {
        Coverage::new(self.config.clone(), product)
    }
    fn market(&self, product: Product, id: &str, enabled: bool) {
        self.owner().run(&format!(
            "insert into h4.geo_markets (product_id, id, name, timezone, enabled)
             values ('{product}', '{id}', 'synthetic', 'UTC', {enabled})"
        ));
    }
    /// `ring` is WKT "lng lat" pairs.
    fn area(&self, product: Product, market: &str, ring: &str, enabled: bool) {
        self.owner().run(&format!(
            "insert into h4.geo_service_areas (product_id, market_id, area, enabled)
             values ('{product}', '{market}',
                     ST_GeogFromText('SRID=4326;MULTIPOLYGON((({ring})))'), {enabled})"
        ));
    }
    /// The legacy answer: the SQL function as the owner, who bypasses row-level security.
    fn legacy(&self, product: Product, lat: f64, lng: f64) -> Vec<String> {
        let owner = self.owner();
        owner
            .runtime
            .block_on(owner.client.query(
                "select market_id from h4.markets_covering_point($1, $2, $3) order by 1",
                &[&product.as_str(), &lat, &lng],
            ))
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect()
    }
}
impl Drop for Database {
    fn drop(&mut self) {
        self.owner = None;
        // Reported, not unwrapped: a panic here would hide the test failure.
        for sql in [
            format!("drop database if exists {} with (force)", self.name),
            format!("drop role if exists {}", self.name),
        ] {
            let admin = &self.admin;
            if let Err(error) = admin.runtime.block_on(admin.client.batch_execute(&sql)) {
                eprintln!("cleanup failed: {sql}: {error}");
            }
        }
    }
}

fn point(lat: f64, lng: f64) -> Point {
    Point::new(lat, lng).unwrap()
}
fn markets(coverage: &mut Coverage, lat: f64, lng: f64) -> Vec<String> {
    coverage.markets_covering(point(lat, lng)).unwrap()
}

const SQUARE: &str = "-80.2 26.0,-80.0 26.0,-80.0 26.2,-80.2 26.2,-80.2 26.0";
const OTHER: &str = "-81.0 25.0,-80.8 25.0,-80.8 25.2,-81.0 25.2,-81.0 25.0";
const ANTIMERIDIAN: &str = "179 0,-179 0,-179 1,179 1,179 0";
const NORTH_WEDGE: &str = "0 80,90 80,0 90,0 80";
const SOUTH_WEDGE: &str = "0 -80,90 -80,0 -90,0 -80";

fn seed(database: &Database) {
    use Product::{Bhive, Recon};
    database.market(Bhive, "sfl", true);
    database.area(Bhive, "sfl", SQUARE, true);
    database.market(Recon, "sfl", true);
    database.area(Recon, "sfl", OTHER, true);
    database.market(Bhive, "off", false);
    database.area(Bhive, "off", "10 10,11 10,11 11,10 11,10 10", true);
    database.market(Bhive, "am", true);
    database.area(Bhive, "am", ANTIMERIDIAN, true);
    database.market(Bhive, "dis-area", true);
    database.area(Bhive, "dis-area", "20 20,21 20,21 21,20 21,20 20", false);
    database.market(Bhive, "north", true);
    database.area(Bhive, "north", NORTH_WEDGE, true);
    database.market(Bhive, "south", true);
    database.area(Bhive, "south", SOUTH_WEDGE, true);
}

#[test]
#[ignore = "needs PostGIS"]
fn boundaries_antimeridian_and_poles_match_the_legacy_function() {
    let database = Database::new(&[Product::Bhive]);
    seed(&database);
    let mut coverage = database.coverage(Product::Bhive);
    let cases: &[(&str, f64, f64, &[&str])] = &[
        ("inside", 26.1, -80.1, &["sfl"]),
        ("west edge", 26.1, -80.2, &["sfl"]),
        ("east edge", 26.1, -80.0, &["sfl"]),
        ("vertex", 26.0, -80.2, &["sfl"]),
        ("opposite vertex", 26.2, -80.0, &["sfl"]),
        ("just west of the edge", 26.1, -80.200_000_1, &[]),
        ("outside every market", 27.0, -80.0, &[]),
        // Edges are geodesics, so they bulge poleward of the parallel joining their ends.
        ("north edge parallel", 26.2, -80.1, &["sfl"]),
        ("south edge parallel", 26.0, -80.1, &[]),
        ("antimeridian east", 0.5, 179.5, &["am"]),
        ("antimeridian 180", 0.5, 180.0, &["am"]),
        ("antimeridian -180", 0.5, -180.0, &["am"]),
        ("antimeridian west", 0.5, -179.5, &["am"]),
        ("antimeridian vertex", 0.0, 179.0, &["am"]),
        ("antimeridian far edge", 0.5, -179.0, &["am"]),
        ("outside the antimeridian area", 0.5, 178.999_999_9, &[]),
        ("same latitude, other side of the world", 0.5, 0.0, &[]),
        ("north pole vertex", 90.0, 0.0, &["north"]),
        ("meridian edge to the north pole", 85.0, 0.0, &["north"]),
        ("inside the north wedge", 85.0, 45.0, &["north"]),
        ("beside the north wedge", 85.0, -45.0, &[]),
        ("south pole vertex", -90.0, 0.0, &["south"]),
        ("inside the south wedge", -85.0, 45.0, &["south"]),
        ("beside the south wedge", -85.0, -45.0, &[]),
    ];
    for &(label, lat, lng, expected) in cases {
        assert_eq!(markets(&mut coverage, lat, lng), expected, "{label}");
        assert_eq!(
            database.legacy(Product::Bhive, lat, lng),
            expected,
            "{label}"
        );
    }
    // PostGIS answers can differ by longitude at a pole, although it is one place.
    // The adapter must report what the legacy function reports for each of them.
    for lat in [90.0, -90.0] {
        for lng in [-180.0, -90.0, 45.0, 90.0, 123.0, 180.0] {
            assert_eq!(
                markets(&mut coverage, lat, lng),
                database.legacy(Product::Bhive, lat, lng),
                "pole at longitude {lng}"
            );
        }
    }
}

#[test]
#[ignore = "needs PostGIS"]
fn disabled_and_overlapping_areas_are_read_fresh() {
    let database = Database::new(&[Product::Bhive]);
    for id in ["zeta", "alpha"] {
        database.market(Product::Bhive, id, true);
        database.area(Product::Bhive, id, SQUARE, true);
    }
    database.area(Product::Bhive, "alpha", SQUARE, true);
    database.area(Product::Bhive, "zeta", OTHER, false);
    database.market(Product::Bhive, "closed", false);
    database.area(Product::Bhive, "closed", SQUARE, true);
    let mut coverage = database.coverage(Product::Bhive);
    assert_eq!(markets(&mut coverage, 26.1, -80.1), ["alpha", "zeta"]);
    assert!(markets(&mut coverage, 25.1, -80.9).is_empty());
    database
        .owner()
        .run("update h4.geo_markets set enabled = false where id = 'zeta'");
    assert_eq!(markets(&mut coverage, 26.1, -80.1), ["alpha"]);
    database
        .owner()
        .run("update h4.geo_service_areas set enabled = false");
    assert!(markets(&mut coverage, 26.1, -80.1).is_empty());
}

#[test]
#[ignore = "needs PostGIS"]
fn a_product_never_sees_another_products_markets() {
    use Product::{Bhive, Recon};
    let database = Database::new(&BOTH);
    seed(&database);
    database.market(Recon, "tow-only", true);
    database.area(Recon, "tow-only", SQUARE, true);
    let mut bhive = database.coverage(Bhive);
    let mut recon = database.coverage(Recon);
    assert_eq!(markets(&mut bhive, 26.1, -80.1), ["sfl"]);
    assert_eq!(markets(&mut recon, 26.1, -80.1), ["tow-only"]);
    assert!(markets(&mut bhive, 25.1, -80.9).is_empty());
    assert_eq!(markets(&mut recon, 25.1, -80.9), ["sfl"]);
}

#[test]
#[ignore = "needs PostGIS"]
fn a_login_without_the_products_role_is_refused() {
    let database = Database::new(&[Product::Bhive]);
    seed(&database);
    let mut recon = database.coverage(Product::Recon);
    // Twice: a refused session must not be kept and used without its role.
    for _ in 0..2 {
        assert_eq!(
            recon.markets_covering(point(25.1, -80.9)),
            Err(CoverageUnavailable)
        );
        assert_eq!(
            recon.distance_m(point(0.0, 0.0), point(0.0, 1.0)),
            Err(CoverageUnavailable)
        );
    }
    // Bound, so its database and login still exist when the query runs.
    let empty = Database::new(&[]);
    let mut nobody = empty.coverage(Product::Bhive);
    assert_eq!(
        nobody.markets_covering(point(26.1, -80.1)),
        Err(CoverageUnavailable)
    );
}

#[test]
#[ignore = "needs PostGIS"]
fn a_slow_or_lost_database_is_unavailable_not_uncovered() {
    let database = Database::new(&[Product::Bhive]);
    seed(&database);
    let mut coverage = database.coverage(Product::Bhive);
    assert_eq!(markets(&mut coverage, 26.1, -80.1), ["sfl"]);
    database
        .owner()
        .run("begin; lock table h4.geo_service_areas in access exclusive mode");
    assert_eq!(
        coverage.markets_covering(point(26.1, -80.1)),
        Err(CoverageUnavailable)
    );
    database.owner().run("rollback");
    assert_eq!(markets(&mut coverage, 26.1, -80.1), ["sfl"]);

    database.admin.run(&format!(
        "select pg_terminate_backend(pid, 5000) from pg_stat_activity where usename = '{}'",
        database.name
    ));
    // The dead connection may be noticed only by the first call.
    let _ = coverage.markets_covering(point(26.1, -80.1));
    // A new session sets the role again; without it the login has no access at all.
    assert_eq!(markets(&mut coverage, 26.1, -80.1), ["sfl"]);

    let mut unreachable = database.config.clone();
    unreachable.dbname("h4_no_such_database");
    assert_eq!(
        Coverage::new(unreachable, Product::Bhive).markets_covering(point(26.1, -80.1)),
        Err(CoverageUnavailable)
    );
}

#[test]
#[ignore = "needs PostGIS"]
fn distance_is_the_spheroid_distance() {
    let database = Database::new(&[Product::Recon]);
    let mut coverage = database.coverage(Product::Recon);
    let mut metres = |a: (f64, f64), b: (f64, f64)| {
        coverage
            .distance_m(point(a.0, a.1), point(b.0, b.1))
            .unwrap()
    };
    assert_eq!(metres((26.1, -80.1), (26.1, -80.1)), 0.0);
    assert!(metres((90.0, 0.0), (90.0, 180.0)).abs() < 1e-6);
    assert!((metres((0.0, 179.9), (0.0, -179.9)) - 22_264.0).abs() < 223.0);
    assert!((metres((90.0, 0.0), (-90.0, 0.0)) - 20_003_931.0).abs() < 2_000.0);
    assert!((metres((0.0, 0.0), (0.0, 1.0)) - 111_319.0).abs() < 112.0);
    let (a, b) = ((26.1224, -80.1373), (25.7617, -80.1918));
    assert!((metres(a, b) - metres(b, a)).abs() < 1e-6);
}

/// The legacy function raises `22003` for these; here they cannot reach the database.
#[test]
fn coordinates_out_of_range_cannot_be_queried() {
    for (lat, lng) in [
        (91.0, 0.0),
        (-91.0, 0.0),
        (0.0, 181.0),
        (0.0, -181.0),
        (f64::NAN, 0.0),
        (0.0, f64::NAN),
        (f64::INFINITY, 0.0),
    ] {
        assert!(Point::new(lat, lng).is_err(), "{lat} {lng}");
    }
}
