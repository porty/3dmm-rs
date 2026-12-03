//! A minimal ISO 9660 writer for tests and fuzz seeds: files and directories from
//! `(path, bytes)` pairs, a primary tree with `NAME.EXT;1` names and optionally a Joliet
//! tree with the names as given, with path tables (other readers want them). No Rock
//! Ridge, one extent per file.

use std::collections::BTreeMap;

use crate::SECTOR;

const S: usize = SECTOR as usize;

#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: BTreeMap<String, usize>,
}

impl Dir {
    fn insert(&mut self, path: &[&str], file: usize) {
        match path {
            [] => {}
            [name] => {
                self.files.insert((*name).to_string(), file);
            }
            [dir, rest @ ..] => self
                .dirs
                .entry((*dir).to_string())
                .or_default()
                .insert(rest, file),
        }
    }
}

/// A directory's records as laid out: `(name bytes, is_dir, child index or file index)`.
struct Laid {
    /// `(name, dir child index | file index, is_dir)` in record order.
    records: Vec<(Vec<u8>, usize, bool)>,
    parent: usize,
    sectors: usize,
    extent: usize,
}

fn name_bytes(name: &str, is_dir: bool, joliet: bool) -> Vec<u8> {
    if joliet {
        let n = if is_dir {
            name.to_string()
        } else {
            format!("{name};1")
        };
        n.encode_utf16().flat_map(u16::to_be_bytes).collect()
    } else {
        let mut n = name.to_ascii_uppercase();
        if !is_dir {
            if !n.contains('.') {
                n.push('.');
            }
            n.push_str(";1");
        }
        n.into_bytes()
    }
}

fn record_len(name_len: usize) -> usize {
    let l = 33 + name_len;
    l + (l & 1)
}

/// Flatten the tree breadth first (index 0 is the root).
fn lay_out(root: &Dir, joliet: bool) -> Vec<Laid> {
    let mut order: Vec<(&Dir, usize)> = vec![(root, 0)];
    let mut laid = Vec::new();
    let mut i = 0;
    while i < order.len() {
        let (dir, parent) = order[i];
        let mut records = Vec::new();
        for (name, sub) in &dir.dirs {
            records.push((name_bytes(name, true, joliet), order.len(), true));
            order.push((sub, i));
        }
        for (name, &file) in &dir.files {
            records.push((name_bytes(name, false, joliet), file, false));
        }
        records.sort_by(|a, b| a.0.cmp(&b.0));
        // "." and ".." then the records, none crossing a sector.
        let mut sectors = 1;
        let mut used = 68;
        for (n, _, _) in &records {
            let l = record_len(n.len());
            if used + l > S {
                sectors += 1;
                used = 0;
            }
            used += l;
        }
        laid.push(Laid {
            records,
            parent,
            sectors,
            extent: 0,
        });
        i += 1;
    }
    laid
}

fn both32(out: &mut [u8], v: u32) {
    out[..4].copy_from_slice(&v.to_le_bytes());
    out[4..8].copy_from_slice(&v.to_be_bytes());
}

fn both16(out: &mut [u8], v: u16) {
    out[..2].copy_from_slice(&v.to_le_bytes());
    out[2..4].copy_from_slice(&v.to_be_bytes());
}

fn record(name: &[u8], extent: usize, size: usize, dir: bool) -> Vec<u8> {
    let mut r = vec![0u8; record_len(name.len())];
    r[0] = r.len() as u8;
    both32(&mut r[2..10], extent as u32);
    both32(&mut r[10..18], size as u32);
    r[18..25].copy_from_slice(&[95, 8, 10, 0, 0, 0, 0]); // 1995-08-10
    r[25] = if dir { 2 } else { 0 };
    both16(&mut r[28..32], 1);
    r[32] = name.len() as u8;
    r[33..33 + name.len()].copy_from_slice(name);
    r
}

fn write_dirs(img: &mut [u8], laid: &[Laid], files: &[(usize, usize)]) {
    for d in laid {
        let size = d.sectors * S;
        let mut at = d.extent * S;
        let end_of = |at: usize| (at / S + 1) * S;
        let parent = &laid[d.parent];
        for (name, extent, sz) in [
            (&[0u8][..], d.extent, size),
            (&[1u8][..], parent.extent, parent.sectors * S),
        ] {
            let r = record(name, extent, sz, true);
            img[at..at + r.len()].copy_from_slice(&r);
            at += r.len();
        }
        for (name, i, is_dir) in &d.records {
            let r = if *is_dir {
                let c = &laid[*i];
                record(name, c.extent, c.sectors * S, true)
            } else {
                let (extent, len) = files[*i];
                record(name, extent, len, false)
            };
            if at + r.len() > end_of(at) {
                at = end_of(at);
            }
            img[at..at + r.len()].copy_from_slice(&r);
            at += r.len();
        }
    }
}

/// The L (little-endian) or M (big-endian) path table of a tree laid out breadth first.
fn path_table(laid: &[Laid], names: &[Vec<u8>], big: bool) -> Vec<u8> {
    let mut t = Vec::new();
    for (d, name) in laid.iter().zip(names) {
        t.push(name.len() as u8);
        t.push(0);
        let (extent, parent) = (d.extent as u32, (d.parent + 1) as u16);
        if big {
            t.extend_from_slice(&extent.to_be_bytes());
            t.extend_from_slice(&parent.to_be_bytes());
        } else {
            t.extend_from_slice(&extent.to_le_bytes());
            t.extend_from_slice(&parent.to_le_bytes());
        }
        t.extend_from_slice(name);
        if name.len() % 2 == 1 {
            t.push(0);
        }
    }
    t
}

/// The directories' names in layout order (the root's is a single 0).
fn dir_names(laid: &[Laid]) -> Vec<Vec<u8>> {
    let mut names = vec![vec![0u8]; laid.len()];
    for d in laid {
        for (name, i, is_dir) in &d.records {
            if *is_dir {
                names[*i] = name.clone();
            }
        }
    }
    names
}

#[allow(clippy::too_many_arguments)]
fn descriptor(
    img: &mut [u8],
    sector: usize,
    kind: u8,
    volume: &str,
    root: &Laid,
    total: usize,
    joliet: bool,
    tables: (usize, usize, usize),
) {
    let d = &mut img[sector * S..(sector + 1) * S];
    d[0] = kind;
    d[1..6].copy_from_slice(b"CD001");
    d[6] = 1;
    let id: Vec<u8> = if joliet {
        volume.encode_utf16().flat_map(u16::to_be_bytes).collect()
    } else {
        volume.as_bytes().to_vec()
    };
    d[40..72].fill(if joliet { 0 } else { b' ' });
    if joliet {
        for c in d[40..72].as_chunks_mut::<2>().0 {
            *c = [0, b' '];
        }
    }
    let n = id.len().min(32);
    d[40..40 + n].copy_from_slice(&id[..n]);
    both32(&mut d[80..88], total as u32);
    if joliet {
        d[88..91].copy_from_slice(b"%/E");
    }
    both16(&mut d[120..124], 1);
    both16(&mut d[124..128], 1);
    both16(&mut d[128..132], S as u16);
    let (table_len, l_at, m_at) = tables;
    both32(&mut d[132..140], table_len as u32);
    d[140..144].copy_from_slice(&(l_at as u32).to_le_bytes());
    d[148..152].copy_from_slice(&(m_at as u32).to_be_bytes());
    let r = record(&[0], root.extent, root.sectors * S, true);
    d[156..156 + r.len()].copy_from_slice(&r);
    d[881] = 1;
}

/// An image holding `files` (`/`-separated paths; directories are made as needed), with
/// a Joliet tree too when `joliet`. Primary names are upper-cased.
pub fn build(volume: &str, files: &[(&str, Vec<u8>)], joliet: bool) -> Vec<u8> {
    let mut root = Dir::default();
    for (i, (path, _)) in files.iter().enumerate() {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        root.insert(&parts, i);
    }
    let mut primary = lay_out(&root, false);
    let mut jol = if joliet {
        lay_out(&root, true)
    } else {
        Vec::new()
    };
    // 16: primary, (17: Joliet), then the terminator.
    let mut next = 17 + usize::from(joliet) + 1;
    for d in primary.iter_mut().chain(jol.iter_mut()) {
        d.extent = next;
        next += d.sectors;
    }
    // Path tables: L then M, for each tree.
    let mut tables = Vec::new();
    for laid in [&primary, &jol] {
        if laid.is_empty() {
            continue;
        }
        let names = dir_names(laid);
        let l = path_table(laid, &names, false);
        let m = path_table(laid, &names, true);
        let sectors = l.len().div_ceil(S);
        tables.push((l, m, next, next + sectors));
        next += 2 * sectors;
    }
    let mut placed = Vec::with_capacity(files.len());
    for (_, data) in files {
        if data.is_empty() {
            placed.push((0, 0));
        } else {
            placed.push((next, data.len()));
            next += data.len().div_ceil(S);
        }
    }
    let total = next;
    let mut img = vec![0u8; total * S];
    for (l, m, l_at, m_at) in &tables {
        img[l_at * S..l_at * S + l.len()].copy_from_slice(l);
        img[m_at * S..m_at * S + m.len()].copy_from_slice(m);
    }
    let t = |i: usize| (tables[i].0.len(), tables[i].2, tables[i].3);
    descriptor(&mut img, 16, 1, volume, &primary[0], total, false, t(0));
    if joliet {
        descriptor(&mut img, 17, 2, volume, &jol[0], total, true, t(1));
    }
    let term = (17 + usize::from(joliet)) * S;
    img[term] = 255;
    img[term + 1..term + 6].copy_from_slice(b"CD001");
    img[term + 6] = 1;
    write_dirs(&mut img, &primary, &placed);
    write_dirs(&mut img, &jol, &placed);
    for ((_, data), (extent, _)) in files.iter().zip(&placed) {
        if !data.is_empty() {
            img[extent * S..extent * S + data.len()].copy_from_slice(data);
        }
    }
    img
}
