//! Geographic search hints and spherical distance. Never use grid steps for ETA.
use h3o::{CellIndex, LatLng, Resolution};
use std::str::FromStr;

#[derive(Debug, PartialEq, Eq)]
pub enum GeoError {
    Latitude,
    Longitude,
    Resolution,
    Cell,
    Rings,
    Radius,
    RadiusTooLarge,
}

/// Degrees, kept private to avoid accidental logging.
#[derive(Clone, Copy)]
pub struct Point {
    degrees: (f64, f64),
    position: LatLng,
}
impl Point {
    pub fn new(lat: f64, lng: f64) -> Result<Self, GeoError> {
        if !(-90.0..=90.).contains(&lat) {
            return Err(GeoError::Latitude);
        }
        if !(-180.0..=180.).contains(&lng) {
            return Err(GeoError::Longitude);
        }
        Ok(Self {
            degrees: (lat, lng),
            position: LatLng::new(lat, lng).map_err(|_| GeoError::Latitude)?,
        })
    }
    /// Original latitude and longitude for authorized geometry operations.
    pub fn degrees(self) -> (f64, f64) {
        self.degrees
    }
}
#[derive(Clone, Copy)]
pub struct LiveResolution(Resolution);
impl Default for LiveResolution {
    fn default() -> Self {
        Self(Resolution::Nine)
    }
}
impl TryFrom<u8> for LiveResolution {
    type Error = GeoError;
    fn try_from(value: u8) -> Result<Self, GeoError> {
        if !(5..=11).contains(&value) {
            return Err(GeoError::Resolution);
        }
        resolution(value).map(Self)
    }
}
fn resolution(value: u8) -> Result<Resolution, GeoError> {
    Resolution::try_from(value).map_err(|_| GeoError::Resolution)
}
pub fn validate_radius(km: f64) -> Result<(), GeoError> {
    if km > 0. && km <= 100. {
        Ok(())
    } else {
        Err(GeoError::Radius)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cell(CellIndex);
impl FromStr for Cell {
    type Err = GeoError;
    fn from_str(s: &str) -> Result<Self, GeoError> {
        s.parse().map(Self).map_err(|_| GeoError::Cell)
    }
}
impl Cell {
    pub fn is_pentagon(self) -> bool {
        self.0.is_pentagon()
    }
    pub fn parent(self, res: u8) -> Result<Self, GeoError> {
        self.0
            .parent(resolution(res)?)
            .map(Self)
            .ok_or(GeoError::Resolution)
    }
    pub fn children(self, res: u8) -> Result<Vec<Self>, GeoError> {
        let current = u8::from(self.0.resolution());
        if !(current..=current + 3).contains(&res) {
            return Err(GeoError::Resolution);
        }
        Ok(self.0.children(resolution(res)?).map(Self).collect())
    }
    pub fn neighbors(self, rings: u32) -> Result<Vec<Self>, GeoError> {
        if rings > 20 {
            return Err(GeoError::Rings);
        }
        Ok(self.disk(rings))
    }
    fn disk(self, rings: u32) -> Vec<Self> {
        self.0.grid_disk_safe(rings).map(Self).collect()
    }
}
impl Point {
    pub fn cell(self, res: LiveResolution) -> Cell {
        Cell(self.position.to_cell(res.0))
    }
    pub fn distance_km(self, other: Self) -> f64 {
        self.position.distance_km(other.position)
    }
    pub fn within(self, other: Self, radius_km: f64) -> Result<bool, GeoError> {
        validate_radius(radius_km)?;
        Ok(self.distance_km(other) <= radius_km)
    }
    /// Legacy local spacing estimate. Filter candidates by point distance.
    /// On RadiusTooLarge use a coarser index or scan all points.
    pub fn candidates(self, radius_km: f64, res: LiveResolution) -> Result<Vec<Cell>, GeoError> {
        validate_radius(radius_km)?;
        let origin = self.cell(res);
        let center = LatLng::from(origin.0);
        let spacing = origin
            .0
            .grid_disk_safe(1)
            .filter(|&c| c != origin.0)
            .map(|c| center.distance_km(c.into()))
            .fold(f64::INFINITY, f64::min);
        let extent = origin
            .0
            .boundary()
            .iter()
            .map(|&p| center.distance_km(p))
            .fold(0., f64::max);
        let rings = ((radius_km + 2. * extent) / (spacing * 3_f64.sqrt() / 2.)).ceil() + 1.;
        if rings > 60. {
            return Err(GeoError::RadiusTooLarge);
        }
        Ok(origin.disk(rings as u32))
    }
}

mod observation;
pub use observation::{ObservationPolicy, Rejection};
