use ironvcs::commands::{add, checkout, commit, content_type, diff, init, status};
use ironvcs::core::{layout::metadata_dir, Object, ObjectHash};
use ironvcs::storage::{model::CHUNK_SIZE, Index, ObjectStore};
use std::fs;

#[test]
fn model_history_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    init::execute(false, Some(root.display().to_string())).unwrap();
    let path = root.join("weights.GGUF");
    let mut data = vec![0; CHUNK_SIZE + 19];
    data[..4].copy_from_slice(b"GGUF");
    data[4] = 3;
    data[8] = 7;
    fs::write(&path, &data).unwrap();
    let name = path.display().to_string();
    let result = content_type::execute_detect(vec![name.clone()]).unwrap();
    assert_eq!(result.details.unwrap()[&name]["gguf"]["tensor_count"], 7);
    let store = ObjectStore::new(&root);
    let stage = || {
        add::execute_at(root.clone(), vec![name.clone()]).unwrap();
        let index = Index::load(&root).unwrap();
        let Object::Model(m) = store
            .read(&ObjectHash(index.entries["weights.GGUF"].hash.clone()))
            .unwrap()
        else {
            panic!()
        };
        m
    };
    let a = stage();
    let first = commit::execute_at(root.clone(), "first".into(), None)
        .unwrap()
        .hash;
    assert!(status::execute_at(root.clone()).unwrap().clean);
    let mut changed = data.clone();
    changed[CHUNK_SIZE] = 255;
    fs::write(&path, &changed).unwrap();
    assert!(!status::execute_at(root.clone()).unwrap().clean);
    let check_diff = |staged, old, new| {
        let d = diff::execute_at(root.clone(), staged, false, false, old, new).unwrap();
        assert_eq!(d.files[0].model.as_ref().unwrap().changed_chunks, 1);
    };
    check_diff(false, None, None);
    let b = stage();
    assert_eq!(a.chunks[0], b.chunks[0]);
    assert_ne!(a.chunks[1], b.chunks[1]);
    check_diff(true, None, None);
    let second = commit::execute_at(root.clone(), "second".into(), None)
        .unwrap()
        .hash;
    check_diff(false, Some(first.clone()), Some(second.clone()));
    let graph = ironvcs::network::transport::walk_commit_graph(
        &store,
        &ObjectHash(second),
        &Default::default(),
    )
    .unwrap();
    assert!(a
        .chunks
        .iter()
        .chain(&b.chunks)
        .all(|id| graph.contains(id)));
    let gc = std::process::Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .arg("gc")
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(gc.status.success(), "{gc:?}");
    let temp = tempfile::tempdir().unwrap();
    let clone = temp.path().join("clone");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .arg("clone")
        .arg(format!("file://{}", root.display()))
        .arg(&clone)
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read(clone.join("weights.GGUF")).unwrap(), changed);
    assert!(status::execute_at(clone).unwrap().clean);

    let git = temp.path().join("export.git");
    let export = std::process::Command::new(env!("CARGO_BIN_EXE_ironvcs"))
        .arg("export-git")
        .arg(&git)
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(export.status.success(), "{export:?}");
    use sha1::Digest;
    use std::io::Read;
    let mut blob = format!("blob {}\0", changed.len()).into_bytes();
    blob.extend_from_slice(&changed);
    let id = hex::encode(sha1::Sha1::digest(&blob));
    let file = fs::File::open(git.join("objects").join(&id[..2]).join(&id[2..])).unwrap();
    let mut restored = Vec::new();
    flate2::read::ZlibDecoder::new(file)
        .read_to_end(&mut restored)
        .unwrap();
    assert_eq!(restored.len(), blob.len());
    assert!(restored == blob);
    fs::write(&path, b"local").unwrap();
    assert!(checkout::execute_at(root.clone(), first.clone(), false, false).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"local");
    fs::write(&path, changed).unwrap();
    checkout::execute_at(root.clone(), first, false, false).unwrap();
    assert_eq!(fs::read(&path).unwrap(), data);
    let (folder, file) = b.chunks[1].as_str().split_at(4);
    fs::remove_file(metadata_dir(&root).join("objects").join(folder).join(file)).unwrap();
    assert!(
        !ironvcs::commands::verify::execute_at(root.clone())
            .unwrap()
            .valid
    );
    assert!(store.prepare_file(&Object::Model(b).hash(), &path).is_err());
    assert_eq!(fs::read(path).unwrap(), data);
}

#[test]
fn classification_and_opaque_storage() {
    let dir = tempfile::tempdir().unwrap();
    let store = ObjectStore::new(dir.path());
    for name in [
        "x.pt2",
        "m.pte",
        "m.ptd",
        "m.ort",
        "m.onnx.data",
        "m.litertlm",
        "model-00001-of-00002.safetensors",
        "pytorch_model-01.bin",
        "x.gguf",
        "x.onnx",
        "x.npz",
        "data.bin",
        "weights.safetensors.index.json",
        "magic",
    ] {
        let path = dir.path().join(name);
        fs::write(
            &path,
            if name == "magic" {
                b"GGUF".as_slice()
            } else {
                b""
            },
        )
        .unwrap();
        let id = store.stage_file(&path).unwrap();
        let obj = store.read(&id).unwrap();
        assert_eq!(
            matches!(obj, Object::Model(_)),
            !matches!(name, "data.bin" | "weights.safetensors.index.json"),
            "{name}"
        );
    }
}
