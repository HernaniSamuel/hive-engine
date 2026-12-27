//! The binary greedy mesher: visible faces are found 32 blocks at a time, as
//! bits of a `u32`, and neighbouring ones that look the same become one
//! rectangle (ADR 0039).

use hive_world::{BlockId, Face};

use crate::Mesher;
use crate::culling::{SIDE, STRIDE, copy_ids, neighbour_hides};
use crate::mesh::ChunkMesh;
use crate::view::ChunkView;

/// The 32 layers of a chunk across one axis, 32 words each, a bit a block.
type Layers = [[u32; SIDE]; SIDE];

/// Which blocks of a chunk are what, as the layers across one axis.
///
/// What a layer, a word and a bit stand for depends on the axis ([`cell`]):
///
/// | face's axis | a layer is | a word is | a bit is |
/// |---|---|---|---|
/// | x | x | y | z |
/// | y | y | z | x |
/// | z | z | y | x |
#[derive(Clone, Copy)]
struct Planes {
    /// The blocks that are not air.
    solid: Layers,
    /// The blocks that hide the faces touching them.
    opaque: Layers,
}

impl Planes {
    /// A chunk of air.
    const EMPTY: Self = Self {
        solid: [[0; SIDE]; SIDE],
        opaque: [[0; SIDE]; SIDE],
    };
}

/// Emits the faces no opaque block hides, as [`CullingMesher`](crate::CullingMesher)
/// does, and merges those that are neighbours in one plane and look the same
/// (equal [`FaceLook`](crate::FaceLook): color once rounded, and texture, of
/// that face) into rectangles. Name `"greedy"`.
///
/// Cut into unit faces its mesh is the culling one. Blocks of different ids
/// merge if they look the same, and only on the faces where they do. A
/// rectangle never leaves its chunk.
///
/// The rectangles come face by face in the order of [`Face::ALL`], then layer
/// by layer, word by word and bit by bit (see the table in the module's
/// source), all rising. Each grows first along the bits, then along the words
/// while the whole run matches.
///
/// # How it is fast
///
/// Air stored as one block and a buried chunk ([`ChunkView::is_buried`]) give
/// an empty mesh at once. Of another chunk the ids are copied once, as the
/// culling mesher does (64 KiB on the heap), and turned into one `u32` a row
/// of 32 blocks along x, one for "not air" and one for "opaque". Those rows are
/// rearranged so that for each of the three axes a layer across it is 32 words
/// (24 KiB on the stack), and the faces of 32 blocks are then found by one
/// `solid & !opaque`. A chunk of one opaque block that is not buried takes the
/// same path: it is fast enough without a case of its own.
#[derive(Clone, Copy, Debug, Default)]
pub struct BinaryGreedyMesher;

impl Mesher for BinaryGreedyMesher {
    fn name(&self) -> &'static str {
        "greedy"
    }

    fn mesh(&self, view: &ChunkView<'_>, out: &mut ChunkMesh) {
        out.clear();
        if view.chunk().uniform() == Some(BlockId::AIR) || view.is_buried() {
            return;
        }
        let ids = copy_ids(view.chunk());
        let table = view.table();

        // One for each axis a face can have, about 24 KiB of stack. A row
        // along x is a word of the y planes as it is, the storage order being
        // x, then z, then y.
        let mut x_planes = Planes::EMPTY;
        let mut y_planes = Planes::EMPTY;
        let mut z_planes = Planes::EMPTY;
        let mut any = 0;
        for (row, blocks) in ids.chunks_exact(SIDE).enumerate() {
            let (mut solid, mut opaque) = (0, 0);
            for (x, &id) in blocks.iter().enumerate() {
                solid |= u32::from(id != BlockId::AIR) << x;
                opaque |= u32::from(table.is_opaque(id)) << x;
            }
            y_planes.solid[row / SIDE][row % SIDE] = solid;
            y_planes.opaque[row / SIDE][row % SIDE] = opaque;
            // Air is never opaque, so no solid block means nothing at all.
            any |= solid;
        }
        if any == 0 {
            return;
        }

        for y in 0..SIDE {
            for z in 0..SIDE {
                z_planes.solid[z][y] = y_planes.solid[y][z];
                z_planes.opaque[z][y] = y_planes.opaque[y][z];
            }
            // The 32 rows of one y, transposed, are the word `y` of every x.
            let mut solid = y_planes.solid[y];
            let mut opaque = y_planes.opaque[y];
            transpose(&mut solid);
            transpose(&mut opaque);
            for x in 0..SIDE {
                x_planes.solid[x][y] = solid[x];
                x_planes.opaque[x][y] = opaque[x];
            }
        }

        // Indexed by `Face::axis`.
        let by_axis = [&x_planes, &y_planes, &z_planes];
        for face in Face::ALL {
            let planes = by_axis[face.axis()];
            for layer in 0..SIDE {
                let next = if face.is_positive() {
                    Some(layer + 1).filter(|&next| next < SIDE)
                } else {
                    layer.checked_sub(1)
                };
                let mut visible = planes.solid[layer];
                match next {
                    Some(next) => {
                        for (word, hidden) in visible.iter_mut().zip(&planes.opaque[next]) {
                            *word &= !hidden;
                        }
                    }
                    None => hide_by_neighbour(view, face, layer, &mut visible),
                }
                merge(view, &ids, face, layer, visible, out);
            }
        }
    }
}

/// The chunk-local coordinates of the block at bit `bit` of word `word` of
/// layer `layer` across `axis` (the table of [`Planes`]). The same order turns
/// the extent of a rectangle, (1, words, bits), into its size along x, y and z.
fn cell(axis: usize, layer: usize, word: usize, bit: usize) -> [usize; 3] {
    match axis {
        0 => [layer, word, bit],
        1 => [bit, layer, word],
        _ => [bit, word, layer],
    }
}

/// Where the block at `at` is in the copy of the ids.
fn index(at: [usize; 3]) -> usize {
    at[0] * STRIDE[0] + at[1] * STRIDE[1] + at[2] * STRIDE[2]
}

/// Coordinates or sizes, at most 32, as [`ChunkMesh::push_rect`] takes them.
fn bytes(of: [usize; 3]) -> [u8; 3] {
    // No truncation: a chunk's side is 32.
    of.map(|value| value as u8)
}

/// Turns a matrix of 32×32 bits over its diagonal: bit `j` of word `i` becomes
/// bit `i` of word `j`. It swaps the two off-diagonal quarters, then those of
/// each quarter, down to single bits (Hacker's Delight, section 7-3).
fn transpose(words: &mut [u32; SIDE]) {
    let mut width = SIDE / 2;
    // The low `width` bits of every group of `2 * width`.
    let mut mask = 0x0000_FFFF_u32;
    while width != 0 {
        let mut low = 0;
        while low < SIDE {
            let swapped = ((words[low] >> width) ^ words[low + width]) & mask;
            words[low + width] ^= swapped;
            words[low] ^= swapped << width;
            // The next word whose `width` bit is 0.
            low = (low + width + 1) & !width;
        }
        width /= 2;
        mask ^= mask << width;
    }
}

/// Clears from `visible`, the blocks of the last layer on the side of `face`,
/// those an opaque block of the neighbour chunk hides. It reads the neighbour
/// only where there is a block to hide (ADR 0023: only its facing border).
fn hide_by_neighbour(view: &ChunkView<'_>, face: Face, layer: usize, visible: &mut [u32; SIDE]) {
    if view.neighbour(face).is_none() {
        return;
    }
    for (word, bits) in visible.iter_mut().enumerate() {
        let mut left = *bits;
        while left != 0 {
            let bit = left.trailing_zeros() as usize;
            left &= left - 1;
            if neighbour_hides(view, bytes(cell(face.axis(), layer, word, bit)), face) {
                *bits &= !(1 << bit);
            }
        }
    }
}

/// Covers the set bits of `visible`, the faces of one layer, with rectangles of
/// one look and pushes them.
fn merge(
    view: &ChunkView<'_>,
    ids: &[BlockId],
    face: Face,
    layer: usize,
    mut visible: [u32; SIDE],
    out: &mut ChunkMesh,
) {
    let table = view.table();
    let axis = face.axis();
    // How far apart in `ids` two blocks one bit, or one word, apart are.
    let bit_step = index(cell(axis, 0, 0, 1));
    let word_step = index(cell(axis, 0, 1, 0));
    for word in 0..SIDE {
        while visible[word] != 0 {
            let bit = visible[word].trailing_zeros() as usize;
            let start = index(cell(axis, layer, word, bit));
            let id = ids[start];
            let look = table.look(id, face);
            // Equal ids spare the look-up, which is what large areas are.
            let same = |at: usize| ids[at] == id || table.look(ids[at], face) == look;

            let mut width = 1;
            while bit + width < SIDE
                && visible[word] & (1 << (bit + width)) != 0
                && same(start + width * bit_step)
            {
                width += 1;
            }
            // `width` is 1 to 32, so the shift is 31 to 0.
            let run = (u32::MAX >> (SIDE - width)) << bit;
            visible[word] &= !run;

            let mut height = 1;
            while word + height < SIDE
                && visible[word + height] & run == run
                && (0..width).all(|i| same(start + height * word_step + i * bit_step))
            {
                visible[word + height] &= !run;
                height += 1;
            }

            out.push_rect(
                bytes(cell(axis, layer, word, bit)),
                bytes(cell(axis, 1, height, width)),
                face,
                table.color(id),
                table.texture(id, face),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transpose_swaps_words_and_bits() {
        // A pattern with no symmetry, from a fixed xorshift.
        let mut state = 0x9E37_79B9_u32;
        let original: [u32; SIDE] = std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        });
        let mut turned = original;
        transpose(&mut turned);
        for (i, word) in original.iter().enumerate() {
            for (j, turned_word) in turned.iter().enumerate() {
                assert_eq!(turned_word >> i & 1, word >> j & 1, "({i}, {j})");
            }
        }
        transpose(&mut turned);
        assert_eq!(turned, original);
    }
}
