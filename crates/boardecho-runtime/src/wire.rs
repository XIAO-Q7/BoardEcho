//! Small typed helpers shared by the JSON entry points.
pub use sim_probe::adapters::json::{obj, JsonValue as V};
pub fn s(v: impl Into<String>) -> V {
    V::String(v.into())
}
pub fn n(v: u64) -> V {
    V::Uint(v)
}
pub fn array(v: impl IntoIterator<Item = V>) -> V {
    V::Array(v.into_iter().collect())
}
pub fn string<'a>(v: &'a V, k: &str) -> Result<&'a str, String> {
    v.get(k)
        .and_then(V::as_str)
        .ok_or_else(|| format!("expected string: {k}"))
}
pub fn integer(v: &V) -> Result<u64, String> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| sim_probe::core::parse_u64(s).ok()))
        .ok_or_else(|| "expected unsigned integer or address".into())
}
pub fn opt_num(v: &V, k: &str, default: u64) -> Result<u64, String> {
    v.get(k)
        .map(integer)
        .transpose()
        .map(|x| x.unwrap_or(default))
}
pub fn flag(v: &V, k: &str, default: bool) -> Result<bool, String> {
    v.get(k)
        .map(|b| b.as_bool().ok_or_else(|| format!("expected boolean: {k}")))
        .transpose()
        .map(|x| x.unwrap_or(default))
}
pub fn items<'a>(v: &'a V, k: &str) -> Result<&'a [V], String> {
    v.get(k)
        .map(|a| a.as_array().ok_or_else(|| format!("expected array: {k}")))
        .transpose()
        .map(|a| a.unwrap_or(&[]))
}
pub use sim_probe::adapters::json::decode_base64 as base64;

/// Native load parameters have the same strict field whitelist, without the ABI operation.
pub fn params(q: &V) -> Result<V, String> {
    let mut fields = q.as_object().ok_or("expected request object")?.clone();
    fields.remove("op");
    Ok(V::Object(fields))
}
