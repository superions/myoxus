use super::*;

/// Key derivations are budgeted over the whole package, not only per file: fifty of
/// LibreOffice's fit, eleven at the per-file cap don't.
#[test]
fn a_packages_key_derivations_share_one_budget() {
    let ours = Params { iterations: ITERATIONS, key_size: Some(32), ..Default::default() };
    let mut spent = 0;
    for _ in 0..50 {
        assert!(charge(&mut spent, &ours).is_ok());
    }
    assert!(charge(&mut spent, &ours).is_err());
    let hostile = Params { iterations: MAX_ITERATIONS, key_size: Some(16), ..Default::default() };
    let mut spent = 0;
    let ok = (0..15).take_while(|_| charge(&mut spent, &hostile).is_ok()).count();
    assert_eq!(ok, 10);
}

#[test]
fn encrypted_entry_without_manifest_size_still_decrypts() {
    let mut w = craft_zip::Writer::new();
    w.add("mimetype", b"application/vnd.oasis.opendocument.text", craft_zip::Compression::Stored).unwrap();
    w.add("content.xml", b"<office:document-content/>", craft_zip::Compression::Deflated).unwrap();
    w.add(
        MANIFEST_PATH,
        br#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#,
        craft_zip::Compression::Deflated,
    )
    .unwrap();
    let plain = w.finish().unwrap();
    let encrypted = encrypt(&plain, "secret").unwrap();

    // Strip `manifest:size="..."` from the encrypted manifest and verify decryption still succeeds.
    let mut z = crate::Package::open(&encrypted, &Limits::DEFAULT).unwrap();
    let manifest_xml = String::from_utf8(z.read(MANIFEST_PATH).unwrap().unwrap()).unwrap();
    let stripped = {
        let start = manifest_xml.find(" manifest:size=\"").expect("manifest:size present");
        let rest = &manifest_xml[start + " manifest:size=\"".len()..];
        let end = rest.find('"').unwrap();
        format!("{}{}", &manifest_xml[..start], &rest[end + 1..])
    };
    let names: Vec<String> = z.names().map(str::to_string).collect();
    let mut rw = craft_zip::Writer::new();
    for name in names {
        let data = if name == MANIFEST_PATH {
            stripped.as_bytes().to_vec()
        } else {
            z.read(&name).unwrap().unwrap()
        };
        let comp = if name == MANIFEST_PATH {
            craft_zip::Compression::Deflated
        } else {
            craft_zip::Compression::Stored
        };
        rw.add(&name, &data, comp).unwrap();
    }
    let repackaged = rw.finish().unwrap();
    let decrypted = decrypt(&repackaged, "secret").expect("decrypt without manifest:size");
    let mut pkg = crate::Package::open(&decrypted, &Limits::DEFAULT).unwrap();
    assert_eq!(pkg.read("content.xml").unwrap().unwrap(), b"<office:document-content/>");
}
