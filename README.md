# 3dmm-rs

A from-scratch Rust implementation of Microsoft 3D Movie Maker (1995) file formats,
rendering and playback, with small cross-platform tools built on top.

Reference material lives in sibling directories (the original MIT source dump and forks);
none of the original content is checked in here.

## Layout

- `crates/` — libraries (file formats, codecs, renderer, content library, movie model)
- `apps/` — small applications (CLI tools and GUI viewers)
- `docs/` — design notes and format documentation

## Content

Tools look for the original content (`*.3cn`, `*.3th`, `*.chk`) in the directory named by
`MM_CONTENT_DIR`, or passed explicitly on the command line. A copy is available in
`../3DMM-McZees-Cut/content-files`.

## License

MIT, like the original source release.
