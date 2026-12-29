use units::{audio, geo, ui};

#[test]
fn clamps() {
    assert_eq!(geo::latitude(100.0), 90.0);
    assert_eq!(geo::latitude(-12.5), -12.5);
    assert_eq!(audio::volume(-1.0), 0.0);
    assert_eq!(ui::opacity(0.5), 0.5);
    assert_eq!(ui::zoom(9.0), 4.0);
    assert_eq!(ui::zoom(0.1), 0.25);
}
