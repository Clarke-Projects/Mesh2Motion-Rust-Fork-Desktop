/// Pure read-only observation arithmetic. The host retains all mesh/geometry
/// object identity and reads, getter order, active/fallback selection and privacy.
pub fn vertex_add(sum: f64, count: f64) -> f64 {
    sum + count
}
pub fn triangle_add(sum: f64, count: f64) -> f64 {
    sum + (count / 3.).floor()
}
pub fn has_model(vertex_count: f64, active_meshes: f64) -> bool {
    vertex_count > 0. || active_meshes > 0.
}
