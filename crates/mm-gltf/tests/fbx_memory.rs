//! Peak memory while converting a hostile FBX file. A test binary of its own, so that no
//! other test allocates at the same time and the peak is this conversion's.

// The counting allocator wraps the system one (unsafe by nature).
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use mm_gltf::fbx::Named;
use mm_gltf::fbx::tree::{Document, Limits, Node, Prop, parse, write_binary};

struct Peak;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(n: usize) {
    let now = NOW.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: forwards every call to `System` unchanged; only counts the bytes in use.
unsafe impl GlobalAlloc for Peak {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grew(l.size());
        // SAFETY: the caller's contract is System's.
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        grew(l.size());
        // SAFETY: as above.
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), Relaxed);
        // SAFETY: as above.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if n >= l.size() {
            grew(n - l.size());
        } else {
            NOW.fetch_sub(l.size() - n, Relaxed);
        }
        // SAFETY: as above.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static GLOBAL: Peak = Peak;

fn n(name: &str, props: Vec<Prop>, children: Vec<Node>) -> Node {
    Node {
        name: name.into(),
        props,
        children,
    }
}

fn s(v: &str) -> Prop {
    Prop::Str(v.into())
}

#[test]
fn corners_over_the_budget_are_refused_before_they_are_expanded() {
    // Review: a 33 KB file whose PolygonVertexIndex has one corner more than the 8 Mi
    // budget allocated 416 MiB (the corners as i64s, their control points, the polygon
    // ranges) before the mesh counted them. The array's length is checked first now:
    // the conversion needs hardly more memory than parsing the file.
    let corners = (8 << 20) + 1;
    let doc = Document {
        version: 7400,
        binary: true,
        roots: vec![
            n(
                "Objects",
                vec![],
                vec![
                    n(
                        "Model",
                        vec![Prop::I64(1), s("M\0\u{1}Model"), s("Mesh")],
                        vec![],
                    ),
                    n(
                        "Geometry",
                        vec![Prop::I64(2), s("G\0\u{1}Geometry"), s("Mesh")],
                        vec![
                            n(
                                "Vertices",
                                vec![Prop::F64Array(vec![0., 0., 0., 1., 0., 0., 0., 1., 0.])],
                                vec![],
                            ),
                            n(
                                "PolygonVertexIndex",
                                vec![Prop::I32Array(vec![0; corners])],
                                vec![],
                            ),
                        ],
                    ),
                ],
            ),
            n(
                "Connections",
                vec![],
                vec![
                    n("C", vec![s("OO"), Prop::I64(1), Prop::I64(0)], vec![]),
                    n("C", vec![s("OO"), Prop::I64(2), Prop::I64(1)], vec![]),
                ],
            ),
        ],
    };
    let bytes = write_binary(&doc, 7400, Some(32));
    drop(doc);
    assert!(bytes.len() < 64 << 10, "{} bytes", bytes.len());
    // The peak of parsing alone (inflating, decoding the array), the same in both.
    let peak_of = |f: &dyn Fn()| {
        let before = NOW.load(Relaxed);
        PEAK.store(before, Relaxed);
        f();
        PEAK.load(Relaxed) - before
    };
    let parsing = peak_of(&|| {
        parse(&bytes, &Limits::default()).expect("parses");
    });
    let converting = peak_of(&|| {
        let r = mm_gltf::fbx::convert(
            Named {
                name: "",
                data: &bytes,
            },
            &[],
            None,
            &mm_gltf::fbx::ConvertOptions::default(),
        );
        let Err(e) = r else { panic!("accepted") };
        let e = e.to_string();
        assert!(e.contains("polygon corners"), "{e}");
    });
    // Expanding the corners would add at least 64 MiB (8 Mi i64s); refused before, the
    // conversion needs little more than the parse.
    assert!(
        converting < parsing + (8 << 20),
        "converting peaks at {} MiB, parsing at {} MiB",
        converting >> 20,
        parsing >> 20
    );
}
