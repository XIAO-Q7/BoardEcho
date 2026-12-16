use crate::adapters::json::{obj, parse_json_strict, JsonValue as V};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub struct PluginPortDef {
    pub name: String,
    pub kind: u32,
    pub direction: u32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PartPluginMeta {
    pub id: String,
    pub display_name: String,
    pub widget: String,
    pub ports: Vec<PluginPortDef>,
    pub params_schema_json: V,
    pub presets: Vec<V>,
    pub controls: Vec<V>,
    pub state_version: u32,
    pub module_sha256: String,
}
fn label<'a>(v: &'a V, k: &str) -> Result<&'a str, String> {
    v.get(k)
        .and_then(V::as_str)
        .filter(|s| !s.trim().is_empty() && s.len() <= 256)
        .ok_or_else(|| format!("invalid {k}"))
}
fn number(v: &V, k: &str) -> Result<u32, String> {
    v.get(k)
        .and_then(V::as_u64)
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| format!("invalid {k}"))
}
fn rows(v: &V, k: &str) -> Result<Vec<V>, String> {
    match v.get(k) {
        None => Ok(vec![]),
        Some(V::Array(a)) if a.len() <= 256 => Ok(a.clone()),
        _ => Err(format!("invalid {k} list")),
    }
}
fn scalar(s: &V, v: &V) -> bool {
    match s.get("type").and_then(V::as_str) {
        Some("boolean") => v.as_bool().is_some(),
        Some("integer") => v.as_i64().is_some_and(|n| {
            let min = s.get("min").and_then(V::as_i64);
            let max = s.get("max").and_then(V::as_i64);
            min.is_none_or(|m| n >= m)
                && max.is_none_or(|m| n <= m)
                && (i128::from(n) - i128::from(min.unwrap_or(0)))
                    % i128::from(s.get("step").and_then(V::as_i64).unwrap_or(1))
                    == 0
        }),
        Some("string") => v.as_str().is_some_and(|v| {
            v.len() <= 4096
                && s.get("options").is_none_or(|a| {
                    a.as_array()
                        .is_some_and(|a| a.iter().any(|o| o.as_str() == Some(v)))
                })
        }),
        _ => false,
    }
}
impl PartPluginMeta {
    pub fn parse(src: &str, sha: &str) -> Result<Self, String> {
        if src.len() > 131072 {
            return Err("descriptor exceeds 128 KiB".into());
        }
        if !sha.is_empty()
            && (sha.len() != 64
                || !sha
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')))
        {
            return Err("invalid module SHA-256".into());
        }
        let v = parse_json_strict(src)?;
        if number(&v, "abi")? != 1 {
            return Err("unsupported part ABI".into());
        }
        let id = label(&v, "id")?;
        if id.len() > 48
            || !id.bytes().next().unwrap().is_ascii_alphanumeric()
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            || matches!(
                id,
                "led"
                    | "button"
                    | "switch"
                    | "signal_generator"
                    | "ws2812"
                    | "ws2812b"
                    | "st7789"
                    | "mpu9250"
                    | "lan8742a"
            )
        {
            return Err("invalid or reserved part id".into());
        }
        let mut seen = BTreeSet::new();
        let mut ports = vec![];
        v.get("ports").ok_or("missing ports")?;
        for p in rows(&v, "ports")? {
            let name = label(&p, "name")?.to_owned();
            let kind = number(&p, "kind")?;
            let direction = number(&p, "direction")?;
            if name.contains('.')
                || !seen.insert(name.clone())
                || !(1..=3).contains(&kind)
                || !(1..=3).contains(&direction)
            {
                return Err("invalid or duplicate part port".into());
            }
            ports.push(PluginPortDef {
                name,
                kind,
                direction,
            });
        }
        let schema = match v.get("params_schema_json") {
            Some(V::String(s)) => parse_json_strict(s)?,
            Some(o) => o.clone(),
            None => return Err("missing params_schema_json".into()),
        };
        let params = schema
            .get("params")
            .and_then(V::as_object)
            .ok_or("missing params schema")?;
        if params.len() > 128 {
            return Err("too many parameters".into());
        }
        for (k, s) in params {
            if k.is_empty() || k.len() > 128 {
                return Err("invalid parameter name".into());
            }
            let ty = label(s, "type")?;
            if ty != "integer"
                && ["min", "max", "step"]
                    .iter()
                    .any(|key| s.get(key).is_some())
                || ty != "string" && s.get("options").is_some()
            {
                return Err(format!("inapplicable constraint for {k}"));
            }
            for key in ["min", "max", "step"] {
                if s.get(key)
                    .is_some_and(|v| v.as_i64().is_none_or(|i| key == "step" && i <= 0))
                {
                    return Err(format!("invalid {key} for {k}"));
                }
            }
            for key in ["label", "description", "group"] {
                if s.get(key).is_some() {
                    label(s, key)?;
                }
            }
            if s.get("options").is_some_and(|v| {
                v.as_array().is_none_or(|a| {
                    a.is_empty() || a.len() > 256 || a.iter().any(|o| o.as_str().is_none())
                })
            }) {
                return Err(format!("invalid options for {k}"));
            }
            if !s.get("default").is_some_and(|d| scalar(s, d)) {
                return Err(format!("invalid default for {k}"));
            }
        }
        let presets = rows(&schema, "presets")?;
        let controls = rows(&schema, "controls")?;
        let display_name = if schema.get("display_name").is_some() {
            label(&schema, "display_name")?
        } else {
            id
        }
        .into();
        let widget = schema
            .get("widget")
            .map(|_| label(&schema, "widget"))
            .transpose()?
            .unwrap_or("telemetry");
        if !matches!(
            widget,
            "telemetry" | "button" | "switch" | "indicator" | "pixel_matrix" | "framebuffer"
        ) {
            return Err("unknown widget".into());
        }
        seen.clear();
        for c in &controls {
            let key = label(c, "key")?;
            label(c, "label")?;
            if c.get("unit").is_some() {
                label(c, "unit")?;
            }
            let kind = label(c, "kind")?;
            if kind == "slider" {
                let mut limits = [None; 3];
                for (i, key) in ["min", "max", "step"].iter().enumerate() {
                    limits[i] = c
                        .get(key)
                        .map(|v| {
                            v.as_f64()
                                .filter(|n| n.is_finite())
                                .ok_or("invalid slider bounds")
                        })
                        .transpose()?;
                }
                let [min, max, step] = limits;
                if min.zip(max).is_some_and(|(lo, hi)| lo > hi)
                    || step.is_some_and(|s| s <= 0.)
                    || c.get("default").is_some_and(|v| {
                        v.as_f64().is_none_or(|n| {
                            !n.is_finite()
                                || min.is_some_and(|m| n < m)
                                || max.is_some_and(|m| n > m)
                        })
                    })
                {
                    return Err("invalid slider bounds or default".into());
                }
            } else if c.get("default").is_some_and(|v| v.as_bool().is_none())
                || ["min", "max", "step"].iter().any(|k| c.get(k).is_some())
            {
                return Err("invalid button or toggle schema".into());
            }
            if !seen.insert(key.into())
                || !matches!(label(c, "kind")?, "toggle" | "button" | "slider")
            {
                return Err("invalid or duplicate control".into());
            }
        }
        let meta = Self {
            id: id.into(),
            display_name,
            widget: widget.into(),
            ports,
            params_schema_json: schema,
            presets,
            controls,
            state_version: number(&v, "state_version")?,
            module_sha256: sha.into(),
        };
        for p in &meta.presets {
            label(p, "name")?;
            meta.params(
                p.get("params")
                    .and_then(V::as_object)
                    .ok_or("invalid preset parameters")?,
            )?;
        }
        Ok(meta)
    }
    pub fn params(&self, over: &BTreeMap<String, V>) -> Result<String, String> {
        let spec = self
            .params_schema_json
            .get("params")
            .unwrap()
            .as_object()
            .unwrap();
        let mut out: BTreeMap<_, _> = spec
            .iter()
            .map(|(k, s)| (k.clone(), s.get("default").unwrap().clone()))
            .collect();
        for (k, v) in over {
            if !spec.get(k).is_some_and(|s| scalar(s, v)) {
                return Err(format!("invalid or unknown parameter {k}"));
            }
            out.insert(k.clone(), v.clone());
        }
        Ok(V::Object(out).to_json_string())
    }
    pub fn catalog(&self) -> V {
        obj([
            ("type", V::String(self.id.clone())),
            ("display_name", V::String(self.display_name.clone())),
            ("widget", V::String(self.widget.clone())),
            ("dynamic", V::Bool(true)),
            (
                "params",
                self.params_schema_json.get("params").unwrap().clone(),
            ),
            ("presets", V::Array(self.presets.clone())),
            ("controls", V::Array(self.controls.clone())),
            (
                "pins",
                V::Array(
                    self.ports
                        .iter()
                        .map(|p| {
                            obj([
                                ("name", V::String(p.name.clone())),
                                (
                                    "kind",
                                    V::String(
                                        ["", "digital", "analog", "serial"][p.kind as usize].into(),
                                    ),
                                ),
                                (
                                    "direction",
                                    V::String(
                                        ["", "input", "output", "bidirectional"]
                                            [p.direction as usize]
                                            .into(),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}
