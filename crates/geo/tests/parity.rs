use h4_geo::Point;
#[test]
fn invalid() {
    assert!(Point::new(91., 0.).is_err());
}
use h4_geo::{Cell, GeoError, LiveResolution};
// H3 C 4.5.0 via the h3-py wheel pinned in uv.lock, latlng_to_cell at resolution 9.
#[test]
fn reference() {
    for (lat, lng, id) in [
        (90., 0., "890326233abffff"),
        (-90., 0., "89f29380e0fffff"),
        (0., 180., "897eb57221bffff"),
        (0., -180., "897eb57221bffff"),
        (26.1224, -80.1373, "8944a13b38fffff"),
        (0., 0., "89754e64993ffff"),
    ] {
        let cell = Point::new(lat, lng)
            .unwrap()
            .cell(LiveResolution::default());
        assert!(cell == id.parse().unwrap());
        assert!(cell.parent(8).unwrap().children(9).unwrap().contains(&cell));
        assert_eq!(cell.neighbors(1).unwrap().len(), 7);
    }
    let pent = "89080000003ffff".parse::<Cell>().unwrap();
    assert!(pent.is_pentagon());
    assert_eq!(pent.neighbors(2).unwrap().len(), 16);
    assert!(pent.neighbors(21).is_err());
    assert!(pent.children(13).is_err());
    assert!(pent.parent(10).is_err());
    assert!("bad".parse::<Cell>().is_err());
}
#[test]
fn radius() {
    let p = Point::new(0., 0.).unwrap();
    let q = Point::new(0., 1.).unwrap();
    assert!((p.distance_km(q) - 111.19505197522943).abs() < 1e-9);
    assert!(p.within(p, 1.).unwrap());
    assert!(!p.within(q, 100.).unwrap());
    assert!(matches!(
        p.candidates(100., LiveResolution::default()),
        Err(GeoError::RadiusTooLarge)
    ));
}

#[test]
fn input_limits() {
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 181., -181.] {
        assert!(Point::new(x, 0.).is_err() && Point::new(0., x).is_err());
    }
    for r in 0..=15 {
        assert_eq!(LiveResolution::try_from(r).is_ok(), (5..=11).contains(&r));
    }
    let p = Point::new(0., 0.).unwrap();
    for r in [0., -1., 100.01, f64::NAN, f64::INFINITY] {
        assert_eq!(p.within(p, r), Err(GeoError::Radius));
        assert!(matches!(
            p.candidates(r, LiveResolution::default()),
            Err(GeoError::Radius)
        ));
    }
}

// Port of tests/geo/test_index.py. Compute destinations independently on a sphere.
fn destination(lat: f64, lng: f64, bearing: i32, km: f64) -> Point {
    let (p, l, b, d) = (
        lat.to_radians(),
        lng.to_radians(),
        f64::from(bearing).to_radians(),
        km / 6371.0088,
    );
    let y = (p.sin() * d.cos() + p.cos() * d.sin() * b.cos()).asin();
    let x = l + (b.sin() * d.sin() * p.cos()).atan2(d.cos() - p.sin() * y.sin());
    Point::new(y.to_degrees(), (x.to_degrees() + 540.) % 360. - 180.).unwrap()
}

#[test]
fn candidate_disks_cover_interior_targets() {
    use h3o::{LatLng, Resolution};
    use std::collections::HashSet;
    for (level, km) in [(9, 1.), (9, 5.), (8, 12.), (7, 40.), (10, 0.3), (6, 100.)] {
        let res = LiveResolution::try_from(level).unwrap();
        let mut origins = vec![
            (26.1224, -80.1373),
            (0., 0.),
            (64., -21.9),
            (-54.8, -68.3),
            (84., 10.),
            (-84., 100.),
            (0., 179.99),
            (0., -179.99),
            (51.5, 0.),
            (64.70000012793487, 10.536199075467644),
            (90., 0.),
            (-90., 0.),
        ];
        for (lat, lng) in origins.clone() {
            let cell = LatLng::new(lat, lng)
                .unwrap()
                .to_cell(Resolution::try_from(level).unwrap());
            let center = LatLng::from(cell);
            for v in cell.boundary().iter() {
                let delta = (center.lng() - v.lng() + 540.) % 360. - 180.;
                origins.push((
                    v.lat() + 0.01 * (center.lat() - v.lat()),
                    (v.lng() + 0.01 * delta + 540.) % 360. - 180.,
                ));
            }
        }
        for (lat, lng) in origins {
            let p = Point::new(lat, lng).unwrap();
            let cells: HashSet<_> = p.candidates(km, res).unwrap().into_iter().collect();
            assert!(cells.contains(&p.cell(res)));
            for bearing in (0..360).step_by(3) {
                let target = destination(lat, lng, bearing, km * 0.999);
                assert!(p.within(target, km).unwrap());
                assert!(
                    cells.contains(&target.cell(res)),
                    "level {level}, bearing {bearing}"
                );
            }
        }
    }
}

#[test]
fn preserve_original_degrees_and_include_radius_boundary() {
    let a = Point::new(26.1224, -80.1373).unwrap();
    let b = Point::new(26.2, -80.1).unwrap();
    assert_eq!(a.degrees(), (26.1224, -80.1373));
    assert!(a.within(b, a.distance_km(b)).unwrap());
}
