//! Great-circle distance on a spherical Earth.

/// Mean Earth radius in statute miles, the value the Python version used.
pub const EARTH_RADIUS_MILES: f64 = 3958.75;

/// Great-circle distance in miles between two points given in decimal degrees.
///
/// Uses the haversine formula, which matches the Python version's spherical law of
/// cosines but stays accurate for very close points.
#[must_use]
pub fn great_circle_miles(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (phi1, phi2) = (lat1.to_radians(), lat2.to_radians());
    let dphi = (lat2 - lat1).to_radians();
    let dlambda = (lon2 - lon1).to_radians();
    let a = (dphi / 2.0).sin().powi(2) + phi1.cos() * phi2.cos() * (dlambda / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_MILES * a.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_distances() {
        assert_eq!(great_circle_miles(37.5, -77.4, 37.5, -77.4), 0.0);
        // Richmond to Glen Allen supercharger, about 9.5 miles straight line.
        let d = great_circle_miles(37.5280639, -77.3554433, 37.6697846, -77.4616425);
        assert!((d - 11.4).abs() < 2.5, "{d}");
        // A quarter of the equator.
        let q = great_circle_miles(0.0, 0.0, 0.0, 90.0);
        assert!((q - std::f64::consts::FRAC_PI_2 * EARTH_RADIUS_MILES).abs() < 1e-6);
        // Symmetric.
        let ab = great_circle_miles(36.9, -81.0, 38.6, -77.3);
        let ba = great_circle_miles(38.6, -77.3, 36.9, -81.0);
        assert!((ab - ba).abs() < 1e-9);
    }
}
