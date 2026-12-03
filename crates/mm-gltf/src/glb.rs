//! A small binary glTF (`.glb`) writer: one buffer, accessors appended as they come.

use serde_json::{Value, json};

/// `bufferView.target` for vertex attributes.
pub const ARRAY_BUFFER: u32 = 34962;
/// `bufferView.target` for indices.
pub const ELEMENT_ARRAY_BUFFER: u32 = 34963;

/// Buffer views and accessors over one binary chunk.
#[derive(Debug, Default)]
pub struct GlbBuilder {
    pub bin: Vec<u8>,
    pub views: Vec<Value>,
    pub accessors: Vec<Value>,
}

fn pad4(v: &mut Vec<u8>, byte: u8) {
    while !v.len().is_multiple_of(4) {
        v.push(byte);
    }
}

impl GlbBuilder {
    /// Append raw bytes as a buffer view; returns its index.
    pub fn view(&mut self, data: &[u8], target: Option<u32>) -> usize {
        pad4(&mut self.bin, 0);
        let off = self.bin.len();
        self.bin.extend_from_slice(data);
        let mut v = json!({"buffer": 0, "byteOffset": off, "byteLength": data.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.views.push(v);
        self.views.len() - 1
    }

    /// A float accessor of `N`-component elements (`SCALAR`, `VEC2`, `VEC3`, `VEC4`).
    pub fn floats<const N: usize>(
        &mut self,
        data: &[[f32; N]],
        target: Option<u32>,
        min_max: bool,
    ) -> usize {
        let bytes: Vec<u8> = data
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let view = self.view(&bytes, target);
        let ty = match N {
            1 => "SCALAR",
            2 => "VEC2",
            3 => "VEC3",
            16 => "MAT4",
            _ => "VEC4",
        };
        let mut a =
            json!({"bufferView": view, "componentType": 5126, "count": data.len(), "type": ty});
        if min_max && !data.is_empty() {
            let mut lo = [f32::INFINITY; N];
            let mut hi = [f32::NEG_INFINITY; N];
            for d in data {
                for k in 0..N {
                    lo[k] = lo[k].min(d[k]);
                    hi[k] = hi[k].max(d[k]);
                }
            }
            a["min"] = json!(lo.to_vec());
            a["max"] = json!(hi.to_vec());
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    /// An unsigned 32-bit index accessor.
    pub fn indices(&mut self, data: &[u32]) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
        self.accessors
            .push(json!({"bufferView": view, "componentType": 5125, "count": data.len(), "type": "SCALAR"}));
        self.accessors.len() - 1
    }

    /// Finish: put the views, accessors and buffer into `doc` and write the GLB container.
    pub fn finish(mut self, mut doc: Value) -> Result<Vec<u8>, String> {
        pad4(&mut self.bin, 0);
        if !self.views.is_empty() {
            doc["bufferViews"] = json!(self.views);
            doc["accessors"] = json!(self.accessors);
            doc["buffers"] = json!([{"byteLength": self.bin.len()}]);
        }
        let mut js = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
        pad4(&mut js, b' ');
        let with_bin = !self.bin.is_empty();
        let total = 12 + 8 + js.len() + if with_bin { 8 + self.bin.len() } else { 0 };
        let total32 = u32::try_from(total).map_err(|_| "glb too large".to_string())?;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&total32.to_le_bytes());
        out.extend_from_slice(&(js.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&js);
        if with_bin {
            out.extend_from_slice(&(self.bin.len() as u32).to_le_bytes());
            out.extend_from_slice(b"BIN\0");
            out.extend_from_slice(&self.bin);
        }
        Ok(out)
    }
}
