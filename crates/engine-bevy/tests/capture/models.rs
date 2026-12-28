//! Models that the tests write themselves: an L, 2 m wide and 2 m high, that stands on its origin and
//! faces the front view.

use std::{fs, path::Path};

use base64::{Engine as _, prelude::BASE64_STANDARD};

use super::{FRONT, Picture, Pixel, capture, engine, path_of, run};

/// Its nodes double the size of the mesh and move it to the middle.
const L: &str = r#"{
    "asset": {"version": "2.0"},
    "scenes": [{"nodes": [0]}],
    "nodes": [{"translation": [-1, 0, 0], "children": [1]}, {"scale": [2, 2, 2], "mesh": 0}],
    "meshes": [{"primitives": [{
        "attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0
    }]}],
    "materials": [{"pbrMetallicRoughness": {"metallicFactor": 0, "baseColorFactor": [1, 0, 1, 1]}}],
    "accessors": [
        {"bufferView": 0, "componentType": 5126, "type": "VEC3", "count": 8, "min": [0, 0, 0], "max": [1, 1, 0]},
        {"bufferView": 1, "componentType": 5126, "type": "VEC2", "count": 8},
        {"bufferView": 2, "componentType": 5123, "type": "SCALAR", "count": 12}
    ],
    "bufferViews": [
        {"buffer": 0, "byteLength": 96},
        {"buffer": 0, "byteOffset": 96, "byteLength": 64},
        {"buffer": 0, "byteOffset": 160, "byteLength": 24}
    ],
    "buffers": [{"uri": "an%20L.bin", "byteLength": 184}]
}"#;
const MAGENTA: &str = r#""baseColorFactor": [1, 0, 1, 1]"#;

/// 16 by 8 pixels, red on the left and green on the right.
const JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDABALDA4MChAODQ4SERATGCgaGBYWGDEjJR0oOjM9PDkzODdASFxOQERXRTc4U\
    G1RV19iZ2hnPk1xeXBkeFxlZ2P/2wBDARESEhgVGC8aGi9jQjhCY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2Nj\
    Y2NjY2NjY2NjY2P/wAARCAAIABADAREAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAABQb/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8Q\
    AFgEBAQEAAAAAAAAAAAAAAAAABQYH/8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAwDAQACEQMRAD8AFFrxSi2Iv//Z";

/// The corners of the mesh, their texture coordinates and the triangles.
fn mesh() -> Vec<u8> {
    let foot = [[0.0, 0.0], [1.0, 0.0], [1.0, 0.5], [0.0, 0.5]];
    let leg = [[0.0, 0.5], [0.5, 0.5], [0.5, 1.0], [0.0, 1.0]];
    let corners = [foot, leg].concat().into_iter();
    let corners = corners.flat_map(|[x, y]| [x, y, 0.0_f32]);
    // The foot takes its color from the left of a texture, and the leg from the right.
    let colors = [[[0.25, 0.5]; 4], [[0.75, 0.5]; 4]].concat().concat();
    let triangles = [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7_u16];
    let numbers = corners.chain(colors).flat_map(f32::to_le_bytes);
    numbers
        .chain(triangles.into_iter().flat_map(u16::to_le_bytes))
        .collect()
}

/// One row of pixels.
fn png(width: u32, pixels: &[u8]) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, 1);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(pixels).unwrap();
    writer.finish().unwrap();
    file
}

/// A texture with one pixel for the foot and one for the leg.
fn texture(foot: Pixel, leg: Pixel) -> Vec<u8> {
    png(2, &[foot, leg].concat())
}

/// Gives the L a texture instead of a color.
fn textured(image: &str) -> String {
    L.replace(MAGENTA, r#""baseColorTexture": {"index": 0}"#)
        .replace(
            r#""buffers":"#,
            &format!(r#""textures": [{{"source": 0}}], "images": [{image}], "buffers":"#),
        )
}

fn glb(json: &str, data: &[u8]) -> Vec<u8> {
    let chunk = |kind: &[u8; 4], padding, content: &[u8]| {
        let mut content = content.to_vec();
        content.resize(content.len().next_multiple_of(4), padding);
        [&(content.len() as u32).to_le_bytes(), &kind[..], &content].concat()
    };
    let chunks = [
        chunk(b"JSON", b' ', json.as_bytes()),
        chunk(b"BIN\0", 0, data),
    ];
    let length = 12 + chunks.concat().len() as u32;
    let header = [*b"glTF", 2_u32.to_le_bytes(), length.to_le_bytes()].concat();
    [header, chunks.concat()].concat()
}

/// The L as a single file.
fn single(json: &str) -> Vec<u8> {
    glb(&json.replace(r#""uri": "an%20L.bin", "#, ""), &mesh())
}

/// Tests run at the same time, so each one has a folder of its own.
fn write(name: &str, content: impl AsRef<[u8]>) -> String {
    let path = path_of(&format!("models/{name}"));
    fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    path
}

fn assign(path: &str) -> String {
    format!(r#"{{"cmd":"set","id":1,"fields":{{"Model.path":"{path}"}}}}"#)
}

fn colors(picture: &Picture) -> [&'static str; 2] {
    // The foot below the right end of the leg, and the leg.
    [picture.at(55, 45), picture.at(45, 35)].map(|[red, green, blue]| {
        let bright = |channel: u8| channel > 100;
        match (bright(red), bright(green), bright(blue)) {
            (true, false, false) => "red",
            (false, true, false) => "green",
            (false, true, true) => "cyan",
            (true, false, true) => "magenta",
            _ => "something else",
        }
    })
}

#[test]
fn a_model_is_upright_and_to_scale_and_replaces_the_primitive() {
    write("scale/an L.bin", mesh());
    let path = write("scale/L.gltf", L);
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#, &assign(&path)]);
    for (command, extent) in [
        (r#"{"cmd":"set","id":1}"#, [40, 30, 59, 49]),
        (
            r#"{"cmd":"set","id":1,"fields":{"Collider.size":[4,4,4],"RigidBody.kind":"static"}}"#,
            [40, 30, 59, 49],
        ),
        (
            r#"{"cmd":"set","id":1,"fields":{"Transform.scale":[1,2,1]}}"#,
            [40, 10, 59, 49],
        ),
        (
            r#"{"cmd":"set","id":1,"fields":{"Transform.scale":[1,1,1],"Transform.rot":[0,0,-90],"Transform.pos":[1,0,0]}}"#,
            [60, 40, 79, 59],
        ),
        (
            r#"{"cmd":"set","id":1,"remove":["Model"],"fields":{"Transform.pos":[0,0,0]}}"#,
            [30, 30, 69, 69],
        ),
    ] {
        run(&mut engine, &[command]);
        let Some(picture) = capture(&mut engine, "model.png", FRONT) else {
            return;
        };
        assert_eq!(picture.extent(), extent, "{command}");
        if extent == [40, 30, 59, 49] {
            assert_eq!(colors(&picture), ["magenta"; 2]);
            assert!(!picture.shows(55, 35), "the L is a square");
        }
    }
}

#[test]
fn models_look_the_same_however_they_are_stored() {
    let (mesh, image) = (mesh(), texture([255, 0, 0], [0, 255, 0]));
    write("stored/an L.bin", &mesh);
    write("stored/image.png", &image);
    write("stored/image.jpg", BASE64_STANDARD.decode(JPEG).unwrap());
    let uri = |data: &[u8]| format!("data:;base64,{}", BASE64_STANDARD.encode(data));

    let apart = textured(r#"{"uri": "image.png"}"#);
    let inline =
        textured(&format!(r#"{{"uri": "{}"}}"#, uri(&image))).replace("an%20L.bin", &uri(&mesh));
    let binary = textured(r#"{"bufferView": 3, "mimeType": "image/png"}"#)
        .replace(
            "24}\n",
            &format!(
                "24}}, {{\"buffer\": 0, \"byteOffset\": 184, \"byteLength\": {}}}\n",
                image.len()
            ),
        )
        .replace(
            r#""uri": "an%20L.bin", "byteLength": 184"#,
            &format!(r#""byteLength": {}"#, mesh.len() + image.len()),
        );
    let paths = [
        write("stored/apart.gltf", apart),
        write("stored/inline.gltf", inline),
        write(
            "stored/binary.glb",
            glb(&binary, &[&mesh[..], &image].concat()),
        ),
        write("stored/jpeg.gltf", textured(r#"{"uri": "image.jpg"}"#)),
    ];
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#]);
    let mut pictures = Vec::new();
    for path in &paths {
        run(&mut engine, &[&assign(path)]);
        let Some(picture) = capture(&mut engine, "stored.png", FRONT) else {
            return;
        };
        assert_eq!(colors(&picture), ["red", "green"], "{path}");
        pictures.push(picture);
    }
    // A JPEG is not exact.
    assert!(pictures[0] == pictures[1] && pictures[1] == pictures[2]);
}

#[test]
fn a_broken_file_is_rejected_with_its_path_and_changes_nothing() {
    write("broken/an L.bin", mesh());
    write("broken/short.bin", &mesh()[..100]);
    write("broken/long.png", png(8193, &[0; 8193 * 3]));
    let good = write("broken/good.gltf", L);
    let whole = single(L);
    let mut no_length = whole.clone();
    no_length[8..12].fill(0);
    let with = |old: &str, new: &str| {
        assert!(L.contains(old), "{old}");
        L.replace(old, new).into_bytes()
    };
    // Bevy would ask for 12 TB.
    let zeros = L
        .replace(r#", "TEXCOORD_0": 1"#, "")
        .replacen(r#""bufferView": 0, "#, "", 1)
        .replacen(
            r#""count": 8"#,
            r#""count": 1000000000000, "sparse": {"count": 1, "indices": {"bufferView": 2, "componentType": 5123}, "values": {"bufferView": 0}}"#,
            1,
        )
        .into_bytes();
    let image = |uri: &str| textured(&format!(r#"{{"uri": "{uri}"}}"#)).into_bytes();
    let files: [(&str, Vec<u8>, &str); 38] = [
        (
            "empty.glb",
            vec![],
            "is not valid glTF: EOF while parsing a value at line 1 column 0",
        ),
        (
            "text.gltf",
            b"not a model".to_vec(),
            "is not valid glTF: expected ident at line 1 column 2",
        ),
        (
            "cut.glb",
            whole[..whole.len() - 9].to_vec(),
            "is not valid glTF: could not completely read the object",
        ),
        (
            "no_length.glb",
            no_length,
            "is not valid glTF: could not completely read the object",
        ),
        (
            "index.gltf",
            with(r#""mesh": 0"#, r#""mesh": 7"#),
            "is not valid glTF: nodes[1].mesh: Index out of bounds",
        ),
        (
            "positions.gltf",
            with(r#""POSITION": 0"#, r#""POSITION": 7"#),
            "is not valid glTF: a mesh needs an accessor that does not exist",
        ),
        (
            "coordinates.gltf",
            with(r#""TEXCOORD_0": 1"#, r#""TEXCOORD_1": 1"#),
            "is not valid glTF: a mesh has TEXCOORD_1 without TEXCOORD_0",
        ),
        (
            "type.gltf",
            with(r#""type": "VEC2""#, r#""type": "SCALAR""#),
            "is not valid glTF: accessors[1] has the wrong type for TEXCOORD_0",
        ),
        (
            "indices.gltf",
            with(r#""indices": 2"#, r#""indices": 1"#),
            "is not valid glTF: accessors[1] has the wrong type for indices",
        ),
        (
            "morph.gltf",
            with(
                r#""indices": 2"#,
                r#""indices": 2, "targets": [{"POSITION": 1}]"#,
            ),
            "is not valid glTF: accessors[1] has the wrong type for a morph target",
        ),
        (
            "count.gltf",
            with(r#""VEC2", "count": 8"#, r#""VEC2", "count": 7"#),
            "is not valid glTF: accessors[1] has 7 items for 8 vertices",
        ),
        (
            "normalized.gltf",
            with(
                r#""VEC2", "count": 8"#,
                r#""VEC2", "count": 8, "normalized": true"#,
            ),
            "is not valid glTF: accessors[1] has the wrong normalized for TEXCOORD_0",
        ),
        (
            "vertices.gltf",
            with(r#""count": 8"#, r#""count": 7"#),
            "a mesh needs vertex 7 and has 7",
        ),
        (
            "fan.gltf",
            with(r#""indices": 2"#, r#""indices": 2, "mode": 6"#),
            "has a line loop or a triangle fan, which cannot be drawn",
        ),
        (
            "skin.gltf",
            with(
                r#""mesh": 0}],"#,
                r#""mesh": 0, "skin": 0}], "skins": [{"joints": [0]}],"#,
            ),
            "is not valid glTF: meshes[0] has a skin and no JOINTS_0 or no WEIGHTS_0",
        ),
        (
            "half_skin.gltf",
            with(
                r#""mesh": 0}],"#,
                r#""mesh": 0}, {"mesh": 0, "skin": 0}], "skins": [{"joints": [0]}],"#,
            ),
            "has meshes[0] with and without a skin, which cannot be drawn",
        ),
        (
            "circle.gltf",
            with(r#""children": [1]"#, r#""children": [0]"#),
            "has nodes in a circle, or more than 64 inside each other",
        ),
        (
            "parents.gltf",
            with(r#""children": [1]"#, r#""children": [1, 1]"#),
            "is not valid glTF: nodes[1] has two parents",
        ),
        (
            "extension.gltf",
            with(
                r#""scenes""#,
                r#""extensionsRequired": ["KHR_draco_mesh_compression"], "scenes""#,
            ),
            "is not valid glTF: extensionsRequired[0] = \"KHR_draco_mesh_compression\": Unsupported extension",
        ),
        (
            "scene.gltf",
            with(r#""scenes": [{"nodes": [0]}],"#, ""),
            "has no scene, or an empty one",
        ),
        (
            "nodes.gltf",
            with(
                r#""scenes": [{"nodes": [0]}]"#,
                r#""scenes": [{"nodes": []}]"#,
            ),
            "has no scene, or an empty one",
        ),
        (
            "buffer.gltf",
            with("an%20L.bin", "no%20buffer.bin"),
            "no buffer.bin: does not exist",
        ),
        (
            "short.gltf",
            with("an%20L.bin", "short.bin"),
            "buffers[0] has 100 bytes instead of 184",
        ),
        (
            "no_buffer.gltf",
            with(r#""uri": "an%20L.bin", "#, ""),
            "buffers[0] has 0 bytes instead of 184",
        ),
        (
            "absolute.gltf",
            with("an%20L.bin", "/an%20L.bin"),
            "/an L.bin: must be a relative path",
        ),
        (
            "base64.gltf",
            with("an%20L.bin", "data:;base64,?"),
            "has a broken data URI: Invalid symbol 63, offset 0.",
        ),
        (
            "data.gltf",
            with("an%20L.bin", "data:,L"),
            "has a data URI without base64",
        ),
        (
            "view.gltf",
            with(r#""byteLength": 24"#, r#""byteLength": 25"#),
            "bufferViews[2] is outside of its buffer",
        ),
        (
            "empty_view.gltf",
            with(r#""byteLength": 24"#, r#""byteLength": 0"#),
            "is not valid glTF: bufferViews[2] is empty",
        ),
        (
            "no_items.gltf",
            with(r#""count": 12"#, r#""count": 0"#),
            "is not valid glTF: accessors[2] has a count of zero",
        ),
        (
            "no_sparse_items.gltf",
            with(
                r#""count": 12"#,
                r#""count": 12, "sparse": {"count": 0, "indices": {"bufferView": 2, "byteOffset": 25, "componentType": 5123}, "values": {"bufferView": 2}}"#,
            ),
            "is not valid glTF: accessors[2] has a count of zero",
        ),
        (
            "accessor.gltf",
            with(r#""count": 12"#, r#""count": 13"#),
            "accessors[2] does not fit in its bufferView",
        ),
        (
            "sparse.gltf",
            with(
                r#""count": 12"#,
                r#""count": 12, "sparse": {"count": 2, "indices": {"bufferView": 2, "componentType": 5123}, "values": {"bufferView": 2, "byteOffset": 22}}"#,
            ),
            "accessors[2] does not fit in its bufferView",
        ),
        (
            "stride.gltf",
            with(
                r#""byteLength": 96"#,
                r#""byteStride": 4, "byteLength": 96"#,
            ),
            "accessors[0] does not fit in its bufferView",
        ),
        (
            "zeros.gltf",
            zeros,
            "accessors[0] has 1000000000000 items, more than the file has bytes",
        ),
        ("image.gltf", image("no.png"), "no.png: does not exist"),
        (
            "format.gltf",
            image("an%20L.bin"),
            "images[0] is not a PNG or a JPEG",
        ),
        (
            "large.gltf",
            image("long.png"),
            "images[0] has 8193 by 1 pixels, and a side may have 8192",
        ),
    ];
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#, &assign(&good)]);
    let before = engine.state();
    let mut reject = |path: &str, reason: &str| {
        let spawn = format!(r#"{{"cmd":"spawn","fields":{{"Model.path":"{path}"}}}}"#);
        for command in [assign(path), spawn] {
            let response = engine.respond(&command).to_string();
            assert_eq!(response, format!("!\tasset_error\t{path}: {reason}\n\n"));
        }
    };
    reject("no/such/model.glb", "does not exist");
    reject(
        env!("CARGO_MANIFEST_DIR").replace('\\', "/").as_str(),
        "is not a file",
    );
    if cfg!(windows) {
        reject(
            "//localhost/share/model.glb",
            "must be on a disk of this machine",
        );
    }
    for (name, content, reason) in files {
        reject(&write(&format!("broken/{name}"), content), reason);
    }
    assert_eq!(engine.state(), before);
}

/// The image is an empty view that starts after the end of its buffer.
#[test]
fn an_image_of_no_bytes_does_not_end_the_session() {
    let json = r#"{
        "asset": {"version": "2.0"}, "scenes": [{"nodes": [0]}], "nodes": [{}],
        "images": [{"bufferView": 0, "mimeType": "image/png"}],
        "bufferViews": [{"buffer": 0, "byteOffset": 8, "byteLength": 0}],
        "buffers": [{"byteLength": 4}]
    }"#;
    let path = write("no_bytes/image.glb", glb(json, &[0; 4]));
    let good = write("no_bytes/L.glb", single(L));
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#, &assign(&good)]);
    let before = engine.state();
    let spawn = format!(r#"{{"cmd":"spawn","fields":{{"Model.path":"{path}"}}}}"#);
    for command in [assign(&path), spawn] {
        assert_eq!(
            engine.respond(&command).to_string(),
            format!("!\tasset_error\t{path}: is not valid glTF: bufferViews[0] is empty\n\n")
        );
        assert_eq!(engine.state(), before);
        run(&mut engine, &[r#"{"cmd":"snapshot"}"#]);
    }
}

#[test]
fn only_assigning_a_model_reads_its_file() {
    let path = write("vanished/L.glb", single(L));
    let spawn = format!(
        r#"{{"cmd":"spawn","add":["RigidBody"],"fields":{{"Collider.size":[1,1,1],"Model.path":"{path}"}}}}"#
    );
    let mut engine = engine(&[&spawn]);
    fs::remove_file(&path).unwrap();
    run(
        &mut engine,
        &[
            r#"{"cmd":"snapshot"}"#,
            r#"{"cmd":"define","component":"Enemy","fields":{"hp":3}}"#,
            r#"{"cmd":"set","id":1,"add":["Enemy","Model"],"fields":{"Collider.size":[2,2,2]}}"#,
            r#"{"cmd":"define","component":"Enemy"}"#,
            r#"{"cmd":"simulate","frames":10,"watch":[]}"#,
            r#"{"cmd":"rollback","snapshot":1}"#,
        ],
    );
    let model = run(&mut engine, &[r#"{"cmd":"query","select":["Model.path"]}"#]);
    assert_eq!(model, format!("id\tModel.path\n1\t{path}\n\n"));

    let missing = format!("!\tasset_error\t{path}: does not exist\n\n");
    assert_eq!(engine.respond(&assign(&path)).to_string(), missing);
    let command = format!(
        r#"{{"cmd":"capture","path":"{}",{FRONT}}}"#,
        path_of("no.png")
    );
    let mut fail = || engine.respond(&command).to_string();
    let response = fail();
    if response.starts_with("!\tno_gpu") {
        return;
    }
    assert_eq!(response, missing);

    // Nobody can tell before drawing it that the pixels of the image are cut short.
    let mut image = texture([255, 0, 0], [0, 255, 0]);
    image.truncate(45);
    write("vanished/image.png", image);
    write(
        "vanished/L.glb",
        single(&textured(r#"{"uri": "image.png"}"#)),
    );
    let response = fail();
    let broken = format!("!\tasset_error\t{path}: cannot be drawn: ");
    let is_one_line = !response.contains(r"\n");
    assert!(response.starts_with(&broken) && is_one_line, "{response}");

    write("vanished/L.glb", single(L));
    let picture = capture(&mut engine, "found.png", FRONT).unwrap();
    assert_eq!(colors(&picture), ["magenta"; 2]);
}

#[test]
fn an_edited_file_shows_in_the_next_picture() {
    let image = |foot, leg| {
        write("edited/image.png", texture(foot, leg));
    };
    image([255, 0, 0], [0, 255, 0]);
    let path = write("edited/L.glb", single(&textured(r#"{"uri": "image.png"}"#)));
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#, &assign(&path)]);
    let mut look = || Some(colors(&capture(&mut engine, "edited.png", FRONT)?));
    let Some(first) = look() else {
        return;
    };
    assert_eq!(first, ["red", "green"]);
    image([0, 255, 0], [255, 0, 0]);
    assert_eq!(look(), Some(["green", "red"]));
    write(
        "edited/L.glb",
        single(&L.replace(MAGENTA, r#""baseColorFactor": [0, 1, 1, 1]"#)),
    );
    assert_eq!(look(), Some(["cyan"; 2]));
}
