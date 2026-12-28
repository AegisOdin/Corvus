//! Reads glTF files and finds out what is wrong with them, without decoding any mesh or image.

use std::{
    borrow::Cow,
    fs,
    io::{Cursor, ErrorKind},
    mem,
    path::{Component, Path, Prefix},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use bevy::gltf::gltf::{
    self, Accessor, Document, Glb, Gltf, Node, Primitive, Semantic,
    accessor::{DataType, Dimensions},
    binary::Header,
    buffer::{Source, View},
    json::{
        Index,
        buffer::{Buffer as JsonBuffer, View as JsonView},
        image::MimeType,
        validation::Error as Problem,
    },
    mesh::{Mode, util::ReadIndices},
};
use engine_core::AssetError;
use image::{ImageFormat, ImageReader};
use percent_encoding::percent_decode_str;

/// How deep the nodes of a scene may nest. Bevy follows them by recursion, and in a debug build the
/// stack of the main thread ends at about 100.
const DEEPEST: usize = 64;

/// Longest side of an image, in pixels. What wgpu promises on any GPU.
const LARGEST_IMAGE: u32 = 8192;

/// Returns the model at `path` as a GLB that contains every file it refers to. Bevy then draws the
/// very bytes that were checked, and equal bytes mean that no file changed.
pub(crate) fn read(path: &str) -> Result<Vec<u8>, AssetError> {
    pack(Path::new(path)).map_err(|reason| AssetError {
        path: path.to_owned(),
        reason,
    })
}

fn pack(path: &Path) -> Result<Vec<u8>, String> {
    // Scripts may come from strangers too, and have no other way to the network.
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    {
        return Err("must be on a disk of this machine".to_owned());
    }
    let Gltf { document, blob } = parse(&content(path)?)?;
    let folder = path.parent().unwrap_or(path);
    let mut data = Vec::new();
    let mut starts = Vec::new();
    for buffer in document.buffers() {
        let bytes = match buffer.source() {
            Source::Uri(uri) => Cow::Owned(fetch(folder, uri)?),
            Source::Bin => Cow::Borrowed(blob.as_deref().unwrap_or_default()),
        };
        let (index, expected) = (buffer.index(), buffer.length());
        let bytes = bytes.get(..expected).ok_or_else(|| {
            let actual = bytes.len();
            format!("buffers[{index}] has {actual} bytes instead of {expected}")
        })?;
        starts.push(data.len());
        data.extend_from_slice(bytes);
    }
    check_ranges(&document, data.len())?;
    check_indices(&document, |buffer| data.get(starts[buffer]..))?;

    let mut root = document.into_json();
    for view in &mut root.buffer_views {
        let offset = view.byte_offset.unwrap_or_default().0 as usize;
        view.byte_offset = Some((starts[view.buffer.value()] + offset).into());
        view.buffer = Index::new(0);
    }
    for (index, image) in root.images.iter_mut().enumerate() {
        if let Some(uri) = image.uri.take() {
            image.buffer_view = Some(Index::new(root.buffer_views.len() as u32));
            root.buffer_views
                .push(append(&mut data, &fetch(folder, &uri)?));
        }
        let view = image
            .buffer_view
            .and_then(|it| root.buffer_views.get(it.value()));
        let mime_type = view.map_or(Err("is missing".to_owned()), |it| check_image(&data, it));
        let mime_type = mime_type.map_err(|reason| format!("images[{index}] {reason}"))?;
        image.mime_type = Some(MimeType(mime_type.to_owned()));
    }
    // Pictures do not move.
    root.animations.clear();
    root.buffers = vec![JsonBuffer {
        byte_length: data.len().into(),
        name: None,
        uri: None,
        extensions: None,
        extras: None,
    }];
    let packed = Glb {
        // Written anew by `to_vec`.
        header: Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: root.to_vec().map_err(|error| error.to_string())?.into(),
        bin: Some(data.into()),
    };
    packed.to_vec().map_err(invalid)
}

fn parse(file: &[u8]) -> Result<Gltf, String> {
    let Gltf { document, blob } = Gltf::from_slice_without_validation(file).map_err(invalid)?;
    let root = document.into_json();
    // Validation would panic, because it asks this accessor for the bounds of the mesh.
    let mut primitives = root.meshes.iter().flat_map(|it| &it.primitives);
    let count = root.accessors.len();
    if primitives.any(|it| it.attributes.values().any(|it| it.value() >= count)) {
        return Err("is not valid glTF: a mesh needs an accessor that does not exist".to_owned());
    }
    let document = Document::from_json(root).map_err(invalid)?;
    let mut scenes = document.scenes();
    if scenes.len() == 0 || scenes.any(|it| it.nodes().len() == 0) {
        return Err("has no scene, or an empty one".to_owned());
    }
    check_nodes(&document)?;
    check_attributes(&document)?;
    Ok(Gltf { document, blob })
}

/// Nothing can catch a stack that overflows, so what is too deep for bevy would end the session.
fn check_nodes(document: &Document) -> Result<(), String> {
    let mut has_parent = vec![false; document.nodes().len()];
    for child in document.nodes().flat_map(|it| it.children()) {
        let index = child.index();
        if mem::replace(&mut has_parent[index], true) {
            return Err(format!("is not valid glTF: nodes[{index}] has two parents"));
        }
    }
    let mut level: Vec<Node> = document.scenes().flat_map(|it| it.nodes()).collect();
    for _ in 0..DEEPEST {
        level = level.iter().flat_map(Node::children).collect();
    }
    if level.is_empty() {
        return Ok(());
    }
    Err(format!(
        "has nodes in a circle, or more than {DEEPEST} inside each other"
    ))
}

/// Validation does not look at this. Bevy leaves out what it cannot use, and then its shaders do not
/// compile, which spoils the whole picture without telling which model it was.
fn check_attributes(document: &Document) -> Result<(), String> {
    use DataType::{F32, U8, U16, U32};
    use Dimensions::{Scalar, Vec2, Vec3, Vec4};

    for primitive in document.meshes().flat_map(|it| it.primitives()) {
        if matches!(primitive.mode(), Mode::LineLoop | Mode::TriangleFan) {
            return Err("has a line loop or a triangle fan, which cannot be drawn".to_owned());
        }
        let vertices = vertices(&primitive);
        let check =
            |accessor: &Accessor, role: &str, kinds: &[Dimensions], numbers: &[DataType]| {
                if kinds.contains(&accessor.dimensions()) && numbers.contains(&accessor.data_type())
                {
                    return Ok(());
                }
                let index = accessor.index();
                Err(format!(
                    "is not valid glTF: accessors[{index}] has the wrong type for {role}"
                ))
            };
        let check_count = |accessor: &Accessor| {
            let (index, count) = (accessor.index(), accessor.count());
            if count == vertices {
                return Ok(());
            }
            Err(format!(
                "is not valid glTF: accessors[{index}] has {count} items for {vertices} vertices"
            ))
        };
        for (semantic, accessor) in primitive.attributes() {
            let (kinds, numbers): (&[_], &[_]) = match semantic {
                Semantic::Positions | Semantic::Normals => (&[Vec3], &[F32]),
                Semantic::Tangents => (&[Vec4], &[F32]),
                Semantic::TexCoords(_) => (&[Vec2], &[F32, U8, U16]),
                Semantic::Colors(_) => (&[Vec3, Vec4], &[F32, U8, U16]),
                Semantic::Joints(_) => (&[Vec4], &[U8, U16]),
                Semantic::Weights(_) => (&[Vec4], &[F32, U8, U16]),
                Semantic::Extras(_) => continue,
            };
            let role = semantic.to_string();
            check(&accessor, &role, kinds, numbers)?;
            check_count(&accessor)?;
            let is_fraction =
                accessor.data_type() != F32 && !matches!(semantic, Semantic::Joints(_));
            if accessor.normalized() != is_fraction {
                return Err(format!(
                    "is not valid glTF: accessors[{}] has the wrong normalized for {role}",
                    accessor.index()
                ));
            }
        }
        if let Some(accessor) = primitive.indices() {
            check(&accessor, "indices", &[Scalar], &[U8, U16, U32])?;
        }
        for target in primitive.morph_targets() {
            let moves = [target.positions(), target.normals(), target.tangents()];
            for accessor in moves.into_iter().flatten() {
                check(&accessor, "a morph target", &[Vec3], &[F32])?;
                check_count(&accessor)?;
            }
        }
        let has = |set| primitive.get(&Semantic::TexCoords(set)).is_some();
        if has(1) && !has(0) {
            return Err("is not valid glTF: a mesh has TEXCOORD_1 without TEXCOORD_0".to_owned());
        }
    }
    check_skins(document)
}

fn check_skins(document: &Document) -> Result<(), String> {
    let mut has_skin = vec![None; document.meshes().len()];
    for node in document.nodes() {
        let Some(mesh) = node.mesh() else {
            continue;
        };
        let (index, is_skinned) = (mesh.index(), node.skin().is_some());
        // Bevy draws all uses of a mesh in the same way.
        if *has_skin[index].get_or_insert(is_skinned) != is_skinned {
            return Err(format!(
                "has meshes[{index}] with and without a skin, which cannot be drawn"
            ));
        }
        let lacks = |semantic| mesh.primitives().any(|it| it.get(&semantic).is_none());
        if is_skinned && (lacks(Semantic::Joints(0)) || lacks(Semantic::Weights(0))) {
            return Err(format!(
                "is not valid glTF: meshes[{index}] has a skin and no JOINTS_0 or no WEIGHTS_0"
            ));
        }
    }
    Ok(())
}

fn vertices(primitive: &Primitive) -> usize {
    let positions = primitive.get(&Semantic::Positions);
    positions.map_or(0, |it| it.count())
}

fn append(data: &mut Vec<u8>, bytes: &[u8]) -> JsonView {
    let start = data.len();
    data.extend_from_slice(bytes);
    JsonView {
        buffer: Index::new(0),
        byte_length: bytes.len().into(),
        byte_offset: Some(start.into()),
        byte_stride: None,
        name: None,
        target: None,
        extensions: None,
        extras: None,
    }
}

/// Reads no more than the header of an image. Returns its MIME type, whatever the file says it is.
fn check_image(data: &[u8], view: &JsonView) -> Result<&'static str, String> {
    let start = view.byte_offset.unwrap_or_default().0 as usize;
    let image = data
        .get(start..)
        .and_then(|it| it.get(..view.byte_length.0 as usize))
        .ok_or("is outside of its buffer")?;
    let format = image::guess_format(image).ok();
    let format = format
        .filter(|it| matches!(it, ImageFormat::Png | ImageFormat::Jpeg))
        .ok_or("is not a PNG or a JPEG")?;
    let (width, height) = ImageReader::with_format(Cursor::new(image), format)
        .into_dimensions()
        .map_err(|error| format!("is broken: {error}"))?;
    if width.max(height) > LARGEST_IMAGE {
        return Err(format!(
            "has {width} by {height} pixels, and a side may have {LARGEST_IMAGE}"
        ));
    }
    Ok(format.to_mime_type())
}

/// The content of what a glTF file calls a URI: data in the URI itself, or a file next to it.
fn fetch(folder: &Path, uri: &str) -> Result<Vec<u8>, String> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (_, data) = data
            .split_once(";base64,")
            .ok_or("has a data URI without base64")?;
        return BASE64_STANDARD
            .decode(data)
            .map_err(|error| format!("has a broken data URI: {error}"));
    }
    let name = percent_decode_str(uri).decode_utf8_lossy();
    // Models come from strangers, and on Windows an absolute path can reach another machine.
    let first = Path::new(&*name).components().next();
    if matches!(first, Some(Component::Prefix(_) | Component::RootDir)) {
        return Err(format!("{name}: must be a relative path"));
    }
    content(&folder.join(&*name)).map_err(|reason| format!("{name}: {reason}"))
}

/// Reading a device, such as `/dev/stdin`, might never end.
fn content(path: &Path) -> Result<Vec<u8>, String> {
    let content =
        fs::metadata(path).and_then(|it| it.is_file().then(|| fs::read(path)).transpose());
    match content {
        Ok(content) => content.ok_or_else(|| "is not a file".to_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => Err("does not exist".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

/// The gltf crate only checks that indices exist. What is empty or lies out of range makes bevy panic,
/// or leave parts of the model out without a word.
fn check_ranges(document: &Document, size: usize) -> Result<(), String> {
    for view in document.views() {
        let (index, length) = (view.index(), view.length());
        if length == 0 {
            return Err(format!("is not valid glTF: bufferViews[{index}] is empty"));
        }
        if !fits(view.offset(), 1, length, 1, view.buffer().length()) {
            return Err(format!("bufferViews[{index}] is outside of its buffer"));
        }
    }
    for accessor in document.accessors() {
        let (index, count) = (accessor.index(), accessor.count());
        if count == 0 || accessor.sparse().is_some_and(|it| it.count() == 0) {
            return Err(format!(
                "is not valid glTF: accessors[{index}] has a count of zero"
            ));
        }
        if !is_inside(&accessor) {
            return Err(format!("accessors[{index}] does not fit in its bufferView"));
        }
        // It stands for zeros. Bevy writes them all out, and running out of memory ends the session.
        if accessor.view().is_none() && count > size {
            return Err(format!(
                "accessors[{index}] has {count} items, more than the file has bytes"
            ));
        }
    }
    Ok(())
}

/// Vertices that do not exist make bevy panic, or the model invisible.
fn check_indices<'a>(
    document: &Document,
    buffer: impl Fn(usize) -> Option<&'a [u8]> + Clone,
) -> Result<(), String> {
    for primitive in document.meshes().flat_map(|it| it.primitives()) {
        let vertices = vertices(&primitive);
        let reader = primitive.reader(|it| buffer(it.index()));
        let indices = reader.read_indices().map(ReadIndices::into_u32);
        if let Some(index) = indices
            .into_iter()
            .flatten()
            .find(|&it| it as usize >= vertices)
        {
            return Err(format!("a mesh needs vertex {index} and has {vertices}"));
        }
    }
    Ok(())
}

fn is_inside(accessor: &Accessor) -> bool {
    let holds = |view: View, offset, count, size| {
        fits(
            offset,
            view.stride().unwrap_or(size),
            count,
            size,
            view.length(),
        )
    };
    let (count, size) = (accessor.count(), accessor.size());
    accessor
        .view()
        .is_none_or(|view| holds(view, accessor.offset(), count, size))
        && accessor.sparse().is_none_or(|sparse| {
            let (indices, values) = (sparse.indices(), sparse.values());
            holds(
                indices.view(),
                indices.offset(),
                sparse.count(),
                indices.index_type().size(),
            ) && holds(values.view(), values.offset(), sparse.count(), size)
        })
}

/// Whether `count` items of `size` bytes, one every `stride` bytes, stay apart and end within
/// `length`. No items never fit, because their offset could be anywhere.
fn fits(offset: usize, stride: usize, count: usize, size: usize, length: usize) -> bool {
    let end = count.checked_sub(1).and_then(|gaps| {
        let last = gaps.checked_mul(stride)?.checked_add(offset)?;
        last.checked_add(size)
    });
    stride >= size && end.is_some_and(|end| end <= length)
}

fn invalid(error: gltf::Error) -> String {
    let gltf::Error::Validation(problems) = &error else {
        return format!("is not valid glTF: {error}");
    };
    // There may be thousands. An extension that is not supported is the cause of all others.
    let is_cause = |it: &&(_, Problem)| it.1 == Problem::Unsupported;
    let worst = problems.iter().find(is_cause).or(problems.first());
    worst.map_or_else(
        || "is not valid glTF".to_owned(),
        |(place, problem)| format!("is not valid glTF: {place}: {problem}"),
    )
}
