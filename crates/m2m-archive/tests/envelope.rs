use m2m_archive::{Archive, Error, Format, Limits, Lookup, Resource};
use std::io::{Cursor, Write};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/envelope")
            .join(format!("{name}.zip")),
    )
    .unwrap()
}
fn open(bytes: &[u8]) -> Archive<'_> {
    Archive::open(bytes, Limits::default()).unwrap()
}
fn err(bytes: &[u8], limits: Limits) -> Error {
    Archive::open(bytes, limits).err().expect("must refuse")
}
fn member(r: Resource) -> String {
    match r {
        Resource::Member(p) => p,
        _ => panic!("member expected"),
    }
}
fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, bytes) in entries {
        if name.ends_with('/') {
            writer.add_directory(*name, o).unwrap();
        } else {
            writer.start_file(*name, o).unwrap();
            writer.write_all(bytes).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}
#[test]
fn exact_nested_real_gltf_and_dae_resources_are_lazy_and_cached() {
    for (name, format) in [
        ("nested-gltf", Format::Gltf),
        ("nested-dae", Format::Dae),
        ("embedded-gltf", Format::Gltf),
    ] {
        let b = fixture(name);
        let mut a = open(&b);
        let m = a.select(None).unwrap();
        assert_eq!(m.format, format);
        assert_eq!(a.decoded_bytes(), 0);
        let doc = a.read(&m.path).unwrap().to_vec();
        assert!(!doc.is_empty());
        let first = a.decoded_bytes();
        assert_eq!(a.read(&m.path).unwrap(), doc);
        assert_eq!(a.decoded_bytes(), first);
        let image = member(
            a.resolve(&m, "../textures/paint%20map.png", Lookup::ExactOnly)
                .unwrap(),
        );
        assert_eq!(image, "textures/paint map.png");
        assert_eq!(&a.read(&image).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
        if format == Format::Gltf {
            let pos = member(
                a.resolve(&m, "../assets/mesh.bin", Lookup::ExactOnly)
                    .unwrap(),
            );
            let uv = member(
                a.resolve(&m, "../assets/uv.bin", Lookup::ExactOnly)
                    .unwrap(),
            );
            assert_eq!(a.read(&pos).unwrap().len(), 36);
            assert_eq!(a.read(&uv).unwrap().len(), 24);
        }
    }
}
#[test]
fn deterministic_selection_and_explicit_choice() {
    let b = fixture("format-priority");
    let a = open(&b);
    assert_eq!(a.select(None).unwrap().format, Format::Gltf);
    assert_eq!(
        a.select(Some("models/rig.dae")).unwrap().format,
        Format::Dae
    );
    for n in ["ambiguous-model", "ambiguous-dae"] {
        let b = fixture(n);
        let a = open(&b);
        assert!(matches!(a.select(None),Err(Error::AmbiguousModels(v)) if v.len()==2));
        assert_eq!(a.select(Some(&a.models()[1].path)).unwrap(), a.models()[1]);
    }
    let b = archive(&[
        ("folder.gltf/", b""),
        ("safe/", b""),
        ("safe/rig.dae", b"x"),
    ]);
    let a = open(&b);
    assert_eq!(a.select(None).unwrap().path, "safe/rig.dae");
}
#[test]
fn exact_wins_and_fallback_is_explicit_unambiguous() {
    for n in [
        "basename-collision",
        "case-collision",
        "encoded-entry-collision",
    ] {
        let b = fixture(n);
        let mut a = open(&b);
        let m = a.select(None).unwrap();
        let pos = member(
            a.resolve(&m, "../assets/mesh.bin", Lookup::ExactOnly)
                .unwrap(),
        );
        assert_eq!(a.read(&pos).unwrap().len(), 36);
        let p = member(
            a.resolve(&m, "../textures/paint%20map.png", Lookup::ExactOnly)
                .unwrap(),
        );
        assert_eq!(&a.read(&p).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    }
    let b = fixture("legacy-unique-fallback");
    let mut a = open(&b);
    let m = a.select(None).unwrap();
    assert!(matches!(
        a.resolve(&m, "mesh.bin", Lookup::ExactOnly),
        Err(Error::MissingResource(_))
    ));
    assert_eq!(
        member(
            a.resolve(&m, "mesh.bin", Lookup::UniqueLegacyAlias)
                .unwrap()
        ),
        "assets/mesh.bin"
    );
    let b = fixture("ambiguous-fallback");
    let mut a = open(&b);
    let m = a.select(None).unwrap();
    assert!(matches!(
        a.resolve(&m, "mesh.bin", Lookup::UniqueLegacyAlias),
        Err(Error::AmbiguousResource(_))
    ));
}
#[test]
fn unsafe_raw_entries_duplicate_and_uri_rejected() {
    for n in ["traversal-entry", "absolute-entry"] {
        assert!(matches!(
            err(&fixture(n), Limits::default()),
            Error::UnsafePath(_)
        ));
    }
    assert!(matches!(
        err(&fixture("duplicate-entry"), Limits::default()),
        Error::DuplicatePath(_)
    ));
    assert!(matches!(
        err(&fixture("symlink-entry"), Limits::default()),
        Error::Unsupported(_)
    ));
    let b = fixture("nested-gltf");
    let mut a = open(&b);
    let m = a.select(None).unwrap();
    for uri in [
        "https://host/map.png",
        "blob:unowned",
        "file:/map.png",
        "../../assets/mesh.bin",
        "%2e%2e/%2e%2e/assets/mesh.bin",
        "../assets/%2fmesh.bin",
        "../assets/%5cmesh.bin",
        "/assets/mesh.bin",
        "../assets/mesh.bin/..",
    ] {
        assert!(
            matches!(
                a.resolve(&m, uri, Lookup::UniqueLegacyAlias),
                Err(Error::UnsafePath(_))
            ),
            "{uri}"
        );
    }
    assert!(matches!(
        a.resolve(&m, "../assets/%GG", Lookup::ExactOnly),
        Err(Error::Malformed(_))
    ));
}
#[test]
fn bounded_inline_and_declared_budgets() {
    let b = fixture("nested-gltf");
    for l in [
        Limits {
            archive_bytes: 5,
            ..Limits::default()
        },
        Limits {
            directory_bytes: 5,
            ..Limits::default()
        },
        Limits {
            entries: 1,
            ..Limits::default()
        },
        Limits {
            name_bytes: 2,
            ..Limits::default()
        },
        Limits {
            entry_bytes: 5,
            ..Limits::default()
        },
        Limits {
            total_bytes: 50,
            ..Limits::default()
        },
    ] {
        assert!(matches!(err(&b, l), Error::Limit(_)));
    }
    let mut a = Archive::open(
        &b,
        Limits {
            inline_bytes: 3,
            ..Limits::default()
        },
    )
    .unwrap();
    let m = a.select(None).unwrap();
    assert_eq!(
        a.resolve(&m, "data:image/png;base64,AAAA", Lookup::ExactOnly)
            .unwrap(),
        Resource::Inline {
            mime: "image/png".into(),
            bytes: vec![0; 3]
        }
    );
    assert_eq!(a.decoded_bytes(), 3);
    for u in [
        "data:text/html;base64,AAAA",
        "data:image/png;base64,AA=",
        "data:image/png;base64,AAAAAAAA",
    ] {
        assert!(a.resolve(&m, u, Lookup::ExactOnly).is_err());
    }
    assert_eq!(a.decoded_bytes(), 3);
    let z = archive(&[("a.gltf", b"x")]);
    let mut a = Archive::open(
        &z,
        Limits {
            total_bytes: 3,
            ..Limits::default()
        },
    )
    .unwrap();
    let m = a.select(None).unwrap();
    let _ = a.read(&m.path).unwrap();
    assert!(matches!(
        a.resolve(&m, "data:image/png;base64,AAAA", Lookup::ExactOnly),
        Err(Error::Limit(_))
    ));
    assert_eq!(a.decoded_bytes(), 1);
}
fn offset_of(bytes: &[u8], sig: &[u8]) -> usize {
    bytes.windows(sig.len()).position(|v| v == sig).unwrap()
}
#[test]
fn malformed_central_and_local_extents_fail_before_decoding() {
    let b = archive(&[("rig.gltf", b"abc")]);
    let c = offset_of(&b, b"PK\x01\x02");
    let e = offset_of(&b, b"PK\x05\x06");
    let mutations = [
        (e + 8, vec![2, 0]),
        (e + 10, vec![2, 0]),
        (e + 12, vec![0, 0, 0, 0]),
        (e + 16, vec![1, 0, 0, 0]),
        (c + 28, vec![255, 255]),
        (c + 42, vec![1, 0, 0, 0]),
        (26, vec![255, 255]),
        (30, vec![b'x']),
        (c + 30, vec![1, 0]),
    ];
    for (at, value) in mutations {
        let mut d = b.clone();
        d[at..at + value.len()].copy_from_slice(&value);
        assert!(
            matches!(
                err(&d, Limits::default()),
                Error::Malformed(_) | Error::UnsafePath(_) | Error::Limit(_)
            ),
            "offset {at}"
        );
    }
    let mut d = b.clone();
    d[e + 8..e + 12].fill(255);
    assert!(matches!(
        err(&d, Limits::default()),
        Error::Unsupported("ZIP64")
    ));
    let mut d = b.clone();
    d[c + 8] = 1;
    assert!(matches!(err(&d, Limits::default()), Error::Unsupported(_)));
}
#[test]
fn crc_failure_not_cached_or_charged() {
    let mut b = archive(&[("rig.gltf", b"abc")]);
    let pos = 30 + "rig.gltf".len();
    b[pos] ^= 1;
    let mut a = open(&b);
    assert!(matches!(a.read("rig.gltf"), Err(Error::Decode(_))));
    assert_eq!(a.decoded_bytes(), 0);
    assert!(a.read("rig.gltf").is_err());
}
#[test]
fn deflate_declared_and_actual_length_bounds() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer.start_file("rig.gltf", o).unwrap();
    writer.write_all(&vec![0u8; 64 * 1024]).unwrap();
    let b = writer.finish().unwrap().into_inner();
    assert!(b.len() < 1024);
    assert!(matches!(
        err(
            &b,
            Limits {
                entry_bytes: 4096,
                ..Limits::default()
            }
        ),
        Error::Limit(_)
    ));
    let mut mutated = b.clone();
    let c = offset_of(&mutated, b"PK\x01\x02");
    mutated[22..26].copy_from_slice(&8u32.to_le_bytes());
    mutated[c + 24..c + 28].copy_from_slice(&8u32.to_le_bytes());
    let mut a = open(&mutated);
    assert!(a.read("rig.gltf").is_err());
    assert_eq!(a.decoded_bytes(), 0);
}
#[test]
fn explicit_data_descriptor_and_zip64_boundary() {
    let b = fixture("descriptor-valid");
    let mut a = open(&b);
    let m = a.select(None).unwrap();
    assert_eq!(a.read(&m.path).unwrap(), b"valid descriptor");
    let bad = fixture("descriptor-bad");
    assert!(matches!(
        err(&bad, Limits::default()),
        Error::Malformed("data descriptor mismatch")
    ));
    let zip64 = fixture("zip64-small");
    assert!(matches!(
        err(&zip64, Limits::default()),
        Error::Unsupported("ZIP64")
    ));
}
#[test]
fn trailing_deflate_byte_is_not_silently_discarded() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer.start_file("rig.gltf", o).unwrap();
    writer.write_all(b"tiny deflate payload").unwrap();
    let mut b = writer.finish().unwrap().into_inner();
    let c = offset_of(&b, b"PK\x01\x02");
    let e = offset_of(&b, b"PK\x05\x06");
    let size = u32::from_le_bytes(b[18..22].try_into().unwrap());
    b.insert(c, 0x55);
    b[18..22].copy_from_slice(&(size + 1).to_le_bytes());
    b[c + 1 + 20..c + 1 + 24].copy_from_slice(&(size + 1).to_le_bytes());
    b[e + 1 + 16..e + 1 + 20].copy_from_slice(&((c + 1) as u32).to_le_bytes());
    let mut a = open(&b);
    assert!(
        a.read("rig.gltf").is_err(),
        "trailing compressed byte was silently discarded"
    );
    assert_eq!(a.decoded_bytes(), 0);
}
