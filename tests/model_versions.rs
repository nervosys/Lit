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
    assert_ne!(a.chunks.last(), b.chunks.last());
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
    use std::io::Read;
    let mut blob = format!("blob {}\0", changed.len()).into_bytes();
    blob.extend_from_slice(&changed);
    let id = hex::encode(ic_hash::Sha1Dc::digest(&blob).unwrap());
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
    let (folder, file) = b.chunks.last().unwrap().as_str().split_at(4);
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

fn push_gguf_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn build_gguf_file(
    context_len: u32,
    file_type: u32,
    tensors: &[(&str, &[u64], u32, u64)],
    payload: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"GGUF");
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&(tensors.len() as u64).to_le_bytes());
    out.extend_from_slice(&3u64.to_le_bytes()); // 3 KV pairs

    push_gguf_str(&mut out, "general.architecture");
    out.extend_from_slice(&8u32.to_le_bytes());
    push_gguf_str(&mut out, "llama");

    push_gguf_str(&mut out, "general.file_type");
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&file_type.to_le_bytes());

    push_gguf_str(&mut out, "llama.context_length");
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&context_len.to_le_bytes());

    for &(name, shape, ggml_type, offset) in tensors {
        push_gguf_str(&mut out, name);
        out.extend_from_slice(&(shape.len() as u32).to_le_bytes());
        for &d in shape {
            out.extend_from_slice(&d.to_le_bytes());
        }
        out.extend_from_slice(&ggml_type.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn build_safetensors_file(header: serde_json::Value, payload: &[u8]) -> Vec<u8> {
    let header_bytes = serde_json::to_vec(&header).unwrap();
    let mut out = Vec::with_capacity(8 + header_bytes.len() + payload.len());
    out.extend_from_slice(&(header_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(payload);
    out
}

fn pseudo_random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.push((state >> 56) as u8);
    }
    out
}

#[test]
fn fastcdc_front_insertion_reuses_shifted_chunks_end_to_end() {
    use ironvcs::storage::model::ChunkingMode;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    init::execute(false, Some(root.display().to_string())).unwrap();

    let path = root.join("weights.gguf");
    let mut v1 = pseudo_random_bytes(2_600_000, 0xCAFE_BABE);
    v1[..4].copy_from_slice(b"GGUF");
    v1[4..8].copy_from_slice(&3u32.to_le_bytes());
    v1[8..16].copy_from_slice(&0u64.to_le_bytes());
    v1[16..24].copy_from_slice(&0u64.to_le_bytes());
    fs::write(&path, &v1).unwrap();

    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c1 = commit::execute_at(root.clone(), "v1".into(), None)
        .unwrap()
        .hash;

    // Insert 200 bytes right after the 24-byte header (shifting every trailing byte)
    let mut v2 = Vec::with_capacity(v1.len() + 200);
    v2.extend_from_slice(&v1[..24]);
    v2.extend_from_slice(&[0xABu8; 200]);
    v2.extend_from_slice(&v1[24..]);
    fs::write(&path, &v2).unwrap();

    let working = diff::execute_at(root.clone(), false, false, false, None, None).unwrap();
    let md = working.files[0].model.as_ref().unwrap();
    assert_eq!(md.chunking, Some(ChunkingMode::FastCdc));
    assert!(
        md.reused_chunks >= 4,
        "FastCDC must reuse most chunks even after inserting bytes near offset 0; got {:?}",
        md
    );

    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c2 = commit::execute_at(root.clone(), "v2".into(), None)
        .unwrap()
        .hash;
    let commit_diff = diff::execute_at(
        root.clone(),
        false,
        false,
        false,
        Some(c1.clone()),
        Some(c2),
    )
    .unwrap();
    let cmd = commit_diff.files[0].model.as_ref().unwrap();
    assert!(cmd.reused_chunks >= 4);

    // Checkout v1 restores byte-identical original weights
    checkout::execute_at(root.clone(), c1, false, false).unwrap();
    assert_eq!(fs::read(&path).unwrap(), v1);
}

#[test]
fn gguf_metadata_and_tensor_level_diff() {
    use ironvcs::core::diff::FileStatus;
    use ironvcs::response::CommandResponse;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    init::execute(false, Some(root.display().to_string())).unwrap();

    let path = root.join("llama.gguf");
    let v1 = build_gguf_file(
        4096,
        1, // F16
        &[
            ("blk.0.attn_q.weight", &[256, 256], 1, 0),
            ("token_embd.weight", &[512, 128], 1, 131072),
        ],
        &vec![0x11u8; 1024],
    );
    fs::write(&path, &v1).unwrap();

    let detected = content_type::execute_detect(vec![path.display().to_string()]).unwrap();
    let gguf_info = &detected.details.unwrap()[&path.display().to_string()]["gguf"];
    assert_eq!(gguf_info["architecture"], "llama");
    assert_eq!(gguf_info["quantization"], "F16");
    assert_eq!(gguf_info["tensors_parsed"], 2);

    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c1 = commit::execute_at(root.clone(), "gguf v1".into(), None)
        .unwrap()
        .hash;

    // v2: bump context_length, quantize to Q4_K_M, quantize attn_q to Q4_K, add output.weight
    let v2 = build_gguf_file(
        8192,
        15, // Q4_K_M
        &[
            ("blk.0.attn_q.weight", &[256, 256], 12, 0),
            ("token_embd.weight", &[512, 128], 1, 36864),
            ("output.weight", &[128, 512], 1, 167936),
        ],
        &vec![0x22u8; 1024],
    );
    fs::write(&path, &v2).unwrap();

    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c2 = commit::execute_at(root.clone(), "gguf v2".into(), None)
        .unwrap()
        .hash;

    let d = diff::execute_at(root.clone(), false, false, false, Some(c1), Some(c2)).unwrap();
    let md = d.files[0].model.as_ref().unwrap();
    assert_eq!(md.format.as_deref(), Some("gguf"));
    assert_eq!(md.old_tensor_count, Some(2));
    assert_eq!(md.new_tensor_count, Some(3));
    assert!(md
        .metadata_changes
        .iter()
        .any(|c| c.key == "llama.context_length"
            && c.status == FileStatus::Modified
            && c.old_value.as_deref() == Some("4096")
            && c.new_value.as_deref() == Some("8192")));
    assert!(md
        .tensor_changes
        .iter()
        .any(|t| t.name == "blk.0.attn_q.weight"
            && t.status == FileStatus::Modified
            && t.old_dtype.as_deref() == Some("F16")
            && t.new_dtype.as_deref() == Some("Q4_K")));
    assert!(md
        .tensor_changes
        .iter()
        .any(|t| t.name == "output.weight" && t.status == FileStatus::Added));

    let human = d.human_readable();
    assert!(human.contains("Model (gguf, fastcdc)"));
    assert!(human.contains("llama.context_length"));
    assert!(human.contains("blk.0.attn_q.weight"));
    assert!(human.contains("output.weight"));
}

#[test]
fn safetensors_metadata_and_tensor_level_diff() {
    use ironvcs::core::diff::FileStatus;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    init::execute(false, Some(root.display().to_string())).unwrap();

    let path = root.join("model.safetensors");
    let v1 = build_safetensors_file(
        serde_json::json!({
            "__metadata__": { "format": "pt", "step": "1000" },
            "layer0.weight": { "dtype": "BF16", "shape": [64, 64], "data_offsets": [0, 8192] },
            "old_head.weight": { "dtype": "BF16", "shape": [64, 16], "data_offsets": [8192, 10240] }
        }),
        &vec![0u8; 10240],
    );
    fs::write(&path, &v1).unwrap();

    let detected = content_type::execute_detect(vec![path.display().to_string()]).unwrap();
    let st_info = &detected.details.unwrap()[&path.display().to_string()]["safetensors"];
    assert_eq!(st_info["tensor_count"], 2);
    assert_eq!(st_info["dtype"], "BF16");

    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c1 = commit::execute_at(root.clone(), "st v1".into(), None)
        .unwrap()
        .hash;

    let v2 = build_safetensors_file(
        serde_json::json!({
            "__metadata__": { "format": "pt", "step": "2000", "finetuned": "true" },
            "layer0.weight": { "dtype": "F16", "shape": [64, 128], "data_offsets": [0, 16384] },
            "new_head.weight": { "dtype": "F16", "shape": [128, 16], "data_offsets": [16384, 20480] }
        }),
        &vec![1u8; 20480],
    );
    fs::write(&path, &v2).unwrap();

    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c2 = commit::execute_at(root.clone(), "st v2".into(), None)
        .unwrap()
        .hash;

    let d = diff::execute_at(root.clone(), false, false, false, Some(c1), Some(c2)).unwrap();
    let md = d.files[0].model.as_ref().unwrap();
    assert_eq!(md.format.as_deref(), Some("safetensors"));
    assert!(md.metadata_changes.iter().any(|c| c.key == "step"
        && c.old_value.as_deref() == Some("1000")
        && c.new_value.as_deref() == Some("2000")));
    assert!(md
        .metadata_changes
        .iter()
        .any(|c| c.key == "finetuned" && c.status == FileStatus::Added));
    assert!(md.tensor_changes.iter().any(|t| t.name == "layer0.weight"
        && t.status == FileStatus::Modified
        && t.old_shape.as_deref() == Some(&[64, 64][..])
        && t.new_shape.as_deref() == Some(&[64, 128][..])));
    assert!(md
        .tensor_changes
        .iter()
        .any(|t| t.name == "old_head.weight" && t.status == FileStatus::Deleted));
    assert!(md
        .tensor_changes
        .iter()
        .any(|t| t.name == "new_head.weight" && t.status == FileStatus::Added));
}

#[test]
fn malformed_model_headers_fall_back_gracefully_to_chunk_diff() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    init::execute(false, Some(root.display().to_string())).unwrap();

    let path = root.join("broken.safetensors");
    fs::write(&path, b"not a valid safetensors header at all").unwrap();
    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c1 = commit::execute_at(root.clone(), "broken v1".into(), None)
        .unwrap()
        .hash;

    fs::write(&path, b"still broken safetensors payload v2").unwrap();
    add::execute_at(root.clone(), vec![path.display().to_string()]).unwrap();
    let c2 = commit::execute_at(root.clone(), "broken v2".into(), None)
        .unwrap()
        .hash;

    let d = diff::execute_at(root.clone(), false, false, false, Some(c1), Some(c2)).unwrap();
    let md = d.files[0].model.as_ref().unwrap();
    assert_eq!(md.format, None);
    assert_eq!(md.changed_chunks, 1);
    assert!(md.metadata_changes.is_empty());
    assert!(md.tensor_changes.is_empty());
}
