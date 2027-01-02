//! The bytes of one value of each type, written out so that a change of the
//! encoding without a new [`ABI`] is seen; and what bad bytes give.

use std::fmt::Debug;

use glam::{Quat, Vec2, Vec3};

use super::*;

/// Numbers as the bytes hold them.
const ONE: [u8; 4] = [0, 0, 0x80, 0x3F];
const TWO: [u8; 4] = [0, 0, 0, 0x40];
const HALF: [u8; 4] = [0, 0, 0, 0x3F];
const ZERO: [u8; 4] = [0; 4];

fn encoded<T: Wire>(value: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    value.encode(&mut bytes);
    bytes
}

/// `value` has these bytes, comes back from them, and no damage to them makes
/// decoding panic: cut anywhere or followed by more they are an error.
fn check<T: Wire + PartialEq + Debug>(value: &T, parts: &[&[u8]]) {
    let bytes = parts.concat();
    assert_eq!(encoded(value), bytes, "{value:?}");
    assert_eq!(T::decode(&bytes).as_ref(), Ok(value));
    for len in 0..bytes.len() {
        assert!(T::decode(&bytes[..len]).is_err(), "{value:?} cut to {len}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(T::decode(&longer), Err(WireError::TrailingBytes));
    // A changed byte may still be a value, so only the absence of a panic.
    for at in 0..bytes.len() {
        for byte in [0, 1, 2, 4, 11, 0x42, 0x80, 0xFF] {
            let mut damaged = bytes.clone();
            damaged[at] = byte;
            let _ = T::decode(&damaged);
        }
    }
}

fn color(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b }
}

fn pos() -> WorldPos {
    WorldPos::new(1, -1, 0x0102_0304_0506_0708)
}

const POS: [&[u8]; 3] = [
    &[1, 0, 0, 0, 0, 0, 0, 0],
    &[0xFF; 8],
    &[8, 7, 6, 5, 4, 3, 2, 1],
];

#[test]
fn the_abi_is_the_sixth() {
    assert_eq!(ABI, 6);
}

#[test]
fn numbers_flags_and_names() {
    check(&0x0102_u16, &[&[2, 1]]);
    check(
        &-2_i64,
        &[&[0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]],
    );
    check(&true, &[&[1]]);
    check(&Some(7_u8), &[&[1, 7]]);
    check(&None::<u8>, &[&[0]]);
    check(&Ok::<u8, u8>(3), &[&[0, 3]]);
    check(&Err::<u8, u8>(3), &[&[1, 3]]);
    check(&"é".to_owned(), &[&[2, 0, 0, 0, 0xC3, 0xA9]]);
    check(&vec![1_u16, 2], &[&[2, 0, 0, 0, 1, 0, 2, 0]]);
    check(&Tick(5), &[&[5, 0, 0, 0, 0, 0, 0, 0]]);
    check(&TickRate::DEFAULT, &[&[30, 0, 0, 0]]);
    check(&Vec2::new(1.0, 2.0), &[&ONE, &TWO]);
    check(&Vec3::new(1.0, 2.0, 0.5), &[&ONE, &TWO, &HALF]);
    check(
        &Quat::from_xyzw(0.5, 1.0, 2.0, 0.0),
        &[&HALF, &ONE, &TWO, &ZERO],
    );
    check(&BlockId::new(0x0201), &[&[1, 2]]);
    check(&TextureId::new(3), &[&[3, 0]]);
    check(&SoundId::new(4), &[&[4, 0]]);
    check(&pos(), &POS);
    check(&Button::A, &[&[0]]);
    check(&Button::Space, &[&[36]]);
    check(&Button::MouseMiddle, &[&[65]]);
}

#[test]
fn every_setting_crosses_as_its_place_in_all() {
    for (number, setting) in Setting::ALL.into_iter().enumerate() {
        check(&setting, &[&[number as u8]]);
    }
    // Those that were here before the sky's keep their numbers, which modules
    // already built hold (ADR 0038).
    let first = [
        Setting::EchoLevel,
        Setting::EchoShortest,
        Setting::EchoPerMetre,
        Setting::MuffledLevel,
        Setting::MuffledCutoff,
        Setting::GameVolume,
        Setting::SaveInterval,
    ];
    for (number, setting) in first.into_iter().enumerate() {
        check(&setting, &[&[number as u8]]);
    }
    check(&Setting::SkyAmount, &[&[7]]);
    check(&(Setting::EchoShortest, 2.0_f32), &[&[1], &TWO]);
    check(&SettingError::NotFinite(Setting::SaveInterval), &[&[0, 6]]);
    let past = Setting::ALL.len() as u8;
    assert_eq!(Setting::decode(&[past]), Err(WireError::BadTag));
    assert_eq!(SettingError::decode(&[0, past]), Err(WireError::BadTag));
    assert_eq!(SettingError::decode(&[1, 0]), Err(WireError::BadTag));
}

#[test]
fn every_button_is_numbered_by_its_place() {
    // That none is missing is checked as `BUTTONS` compiles.
    for (number, &button) in BUTTONS.iter().enumerate() {
        assert_eq!(button as usize, number, "{button:?}");
    }
}

#[test]
fn a_tick_input() {
    let mut input = TickInput {
        tick: Tick(2),
        look: Look::new(Vec2::new(1.0, 2.0)),
        voice: Loudness::new(0.5),
        ..TickInput::default()
    };
    input.down.insert(crate::ActionId::new(0));
    input.pressed.insert(crate::ActionId::new(65));
    input.released.insert(crate::ActionId::new(255));
    // Set out of order: the values go by id.
    input.params.set(ParamId::new(31), 2.0);
    input.params.set(ParamId::new(1), 1.0);
    let zeros = [0_u8; 8];
    check(
        &input,
        &[
            &[2, 0, 0, 0, 0, 0, 0, 0],
            &[1, 0, 0, 0, 0, 0, 0, 0],
            &zeros,
            &zeros,
            &zeros,
            &zeros,
            &[2, 0, 0, 0, 0, 0, 0, 0],
            &zeros,
            &zeros,
            &zeros,
            &zeros,
            &zeros,
            &[0, 0, 0, 0, 0, 0, 0, 0x80],
            &[2, 0, 0, 0x80],
            &ONE,
            &TWO,
            &ONE,
            &TWO,
            &HALF,
        ],
    );
}

#[test]
fn a_present_input_and_a_frame() {
    check(
        &PresentInput {
            alpha: 0.5,
            look: Look::new(Vec2::new(1.0, 2.0)),
        },
        &[&HALF, &ONE, &TWO],
    );

    let frame = Frame {
        clear_color: color(1.0, 2.0, 0.5),
        camera: Camera {
            position: Vec3::new(1.0, 0.0, 2.0),
            rotation: Quat::IDENTITY,
            fov_y: 0.5,
        },
        cubes: vec![Cube {
            center: Vec3::new(0.5, 0.5, 0.5),
            size: 2.0,
            color: color(0.0, 1.0, 0.0),
        }],
        target: Some(Target {
            reach: 2.0,
            color: color(1.0, 1.0, 1.0),
        }),
        crosshair: None,
    };
    check(
        &frame,
        &[
            &ONE,
            &TWO,
            &HALF,
            // The camera: position, rotation, field of view.
            &ONE,
            &ZERO,
            &TWO,
            &ZERO,
            &ZERO,
            &ZERO,
            &ONE,
            &HALF,
            // One cube.
            &[1, 0, 0, 0],
            &HALF,
            &HALF,
            &HALF,
            &TWO,
            &ZERO,
            &ONE,
            &ZERO,
            // The target, then no crosshair.
            &[1],
            &TWO,
            &ONE,
            &ONE,
            &ONE,
            &[0],
        ],
    );
}

#[test]
fn the_known_names() {
    let known = KnownNames {
        blocks: vec!["a:b".to_owned()],
        textures: vec!["c:d".to_owned(), "e:f".to_owned()],
    };
    check(
        &known,
        &[
            &[1, 0, 0, 0],
            &[3, 0, 0, 0],
            b"a:b",
            &[2, 0, 0, 0],
            &[3, 0, 0, 0],
            b"c:d",
            &[3, 0, 0, 0],
            b"e:f",
        ],
    );
}

#[test]
fn the_declarations() {
    let declared = Declarations {
        actions: vec![ActionDef {
            name: "a:b".to_owned(),
            default: Button::B,
        }],
        params: vec![ParamDef {
            name: "p:q".to_owned(),
            min: 0.0,
            max: 2.0,
            default: 1.0,
        }],
        textures: vec![TextureDef {
            name: "t:t".to_owned(),
            png: vec![9, 8],
            path: None,
        }],
        blocks: vec![BlockDef {
            name: "k:k".to_owned(),
            color: color(1.0, 0.0, 0.0),
            opaque: false,
            textures: Some(BlockTextures {
                pos_x: TextureId::new(1),
                neg_x: TextureId::new(2),
                pos_y: TextureId::new(3),
                neg_y: TextureId::new(4),
                pos_z: TextureId::new(5),
                neg_z: TextureId::new(6),
            }),
        }],
        sounds: vec![SoundDef {
            name: "s:s".to_owned(),
            wav: vec![7],
        }],
        biomes: vec![biome(None)],
        trees: vec![tree(None)],
        stages: vec![StageDef {
            name: "z:z".to_owned(),
            version: 3,
            values: vec!["v".to_owned()],
            map: Some(16),
            ground: None,
        }],
    };
    check(
        &declared,
        &[
            &[1, 0, 0, 0, 3, 0, 0, 0],
            b"a:b",
            &[1],
            &[1, 0, 0, 0, 3, 0, 0, 0],
            b"p:q",
            &ZERO,
            &TWO,
            &ONE,
            &[1, 0, 0, 0, 3, 0, 0, 0],
            b"t:t",
            &[2, 0, 0, 0, 9, 8],
            &[1, 0, 0, 0, 3, 0, 0, 0],
            b"k:k",
            &ONE,
            &ZERO,
            &ZERO,
            &[0, 1],
            &[1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0],
            &[1, 0, 0, 0, 3, 0, 0, 0],
            b"s:s",
            &[1, 0, 0, 0, 7],
            &[1, 0, 0, 0],
            &BIOME.concat(),
            &[0],
            &[1, 0, 0, 0],
            &TREE_BEFORE_CROWN.concat(),
            &[0],
            &TREE_AFTER_CROWN.concat(),
            &[1, 0, 0, 0, 3, 0, 0, 0],
            b"z:z",
            &[3, 0, 0, 0],
            &[1, 0, 0, 0, 1, 0, 0, 0],
            b"v",
            &[1, 16, 0],
            &[0],
        ],
    );
}

fn tree(crown: Option<Crown>) -> TreeDef {
    TreeDef {
        name: "o:o".to_owned(),
        trunk: BlockId::new(1),
        height: [7, 10],
        crown,
        spacing: 5,
        on: vec![BlockId::new(2), BlockId::new(3)],
        grows: vec![Growth {
            biome: "b:b".to_owned(),
            density: 0.5,
        }],
    }
}

/// The bytes of [`tree`] around its `crown`.
const TREE_BEFORE_CROWN: [&[u8]; 4] = [&[3, 0, 0, 0], b"o:o", &[1, 0], &[7, 10]];
const TREE_AFTER_CROWN: [&[u8]; 6] = [
    &[5],
    &[2, 0, 0, 0],
    &[2, 0, 3, 0],
    &[1, 0, 0, 0, 3, 0, 0, 0],
    b"b:b",
    &HALF,
];

#[test]
fn a_tree_with_each_shape_of_crown_and_with_none() {
    let crown = |shape| Crown {
        leaves: BlockId::new(4),
        shape,
    };
    for (crown, bytes) in [
        (None, &[0][..]),
        (
            Some(crown(CrownShape::Ball { radius: 3 })),
            &[1, 4, 0, 0, 3],
        ),
        (
            Some(crown(CrownShape::Cone {
                radius: 3,
                height: 8,
            })),
            &[1, 4, 0, 1, 3, 8],
        ),
    ] {
        check(
            &tree(crown),
            &[
                &TREE_BEFORE_CROWN.concat(),
                bytes,
                &TREE_AFTER_CROWN.concat(),
            ],
        );
    }
    assert_eq!(CrownShape::decode(&[2, 1]), Err(WireError::BadTag));
}

fn biome(high: Option<HighGround>) -> BiomeDef {
    BiomeDef {
        name: "b:b".to_owned(),
        color: color(1.0, 2.0, 0.5),
        climate: Climate {
            temperature: 0.5,
            humidity: 1.0,
        },
        land: TerrainDef {
            base_height: 1.0,
            amplitude: 2.0,
            wavelength: 0.5,
            octaves: 3,
            roughness: 1.0,
            soil_depth: 4,
            surface: BlockId::new(1),
            soil: BlockId::new(2),
            rock: BlockId::new(3),
        },
        high,
    }
}

/// The bytes of [`biome`] before its `high`.
const BIOME: [&[u8]; 14] = [
    &[3, 0, 0, 0],
    b"b:b",
    &ONE,
    &TWO,
    &HALF,
    // The climate, then the land.
    &HALF,
    &ONE,
    &ONE,
    &TWO,
    &HALF,
    &[3],
    &ONE,
    &[4],
    &[1, 0, 2, 0, 3, 0],
];

#[test]
fn a_biome_with_and_without_high_ground() {
    check(&biome(None), &[&BIOME.concat(), &[0]]);
    let high = HighGround {
        from: 2.0,
        surface: BlockId::new(4),
        soil: BlockId::new(5),
    };
    check(
        &biome(Some(high)),
        &[&BIOME.concat(), &[1], &TWO, &[4, 0, 5, 0]],
    );
}

#[test]
fn the_land_of_biomes() {
    let def = |sea| WorldGenDef {
        seed: 1,
        land: Land::Biomes(BiomeLayout {
            size: 2.0,
            blend: 0.5,
            trees: 1.0,
            sea,
        }),
        stages: Vec::new(),
    };
    let head: &[&[u8]] = &[&[1, 0, 0, 0, 0, 0, 0, 0], &[1], &TWO, &HALF, &ONE];
    let no_stages: &[u8] = &ZERO;
    check(&def(None), &[&head.concat(), &[0], no_stages]);
    let sea = SeaDef {
        level: 2.0,
        share: 0.5,
        size: 2.0,
        coast: 1.0,
        depth: 0.5,
        beach_height: 3,
        water: BlockId::new(4),
        floor: BlockId::new(5),
        beach: BlockId::AIR,
    };
    check(
        &def(Some(sea)),
        &[
            &head.concat(),
            &[1],
            &TWO,
            &HALF,
            &TWO,
            &ONE,
            &HALF,
            &[3, 4, 0, 5, 0, 0, 0],
            no_stages,
        ],
    );
    assert_eq!(Land::decode(&[3]), Err(WireError::BadTag));
}

#[test]
fn the_stages_of_a_world_and_what_their_code_is_told() {
    let def = WorldGenDef {
        seed: 1,
        land: Land::Empty,
        stages: vec![
            StageUse {
                stage: StageId::new(3),
                place: Place::AfterTrees,
                values: vec![0.5, 2.0],
            },
            StageUse {
                stage: StageId::new(0),
                place: Place::BeforeTrees,
                values: Vec::new(),
            },
        ],
    };
    let seed: &[u8] = &[1, 0, 0, 0, 0, 0, 0, 0];
    check(
        &def,
        &[
            seed,
            &[2],
            &[2, 0, 0, 0],
            &[3, 1],
            &[2, 0, 0, 0],
            &HALF,
            &TWO,
            &[0, 0],
            &ZERO,
        ],
    );
    assert_eq!(Place::decode(&[2]), Err(WireError::BadTag));
    check(
        &StageWorld {
            seed: 1,
            biomes: vec!["b:b".to_owned()],
            stages: vec![StageStart {
                stage: StageId::new(3),
                seed: 2,
                values: vec![0.5],
            }],
        },
        &[
            seed,
            &[1, 0, 0, 0, 3, 0, 0, 0],
            b"b:b",
            &[1, 0, 0, 0],
            &[3],
            &[2, 0, 0, 0, 0, 0, 0, 0],
            &[1, 0, 0, 0],
            &HALF,
        ],
    );
}

#[test]
fn what_a_stage_is_asked_and_told_of_the_ground() {
    let chunk = ChunkPos::new(1, -1, 2).unwrap();
    let place: [&[u8]; 3] = [
        &[1, 0, 0, 0, 0, 0, 0, 0],
        &[0xFF; 8],
        &[2, 0, 0, 0, 0, 0, 0, 0],
    ];
    check(&chunk, &place);
    // The request of `hive_stage`, with a chunk of one block.
    check(
        &(
            StageId::new(4),
            (chunk, (0x0102_u64, Some(BlockId::new(7)))),
        ),
        &[
            &[4],
            place[0],
            place[1],
            place[2],
            &[2, 1, 0, 0, 0, 0, 0, 0],
            &[1, 7, 0],
        ],
    );
    let past = [(ChunkPos::MAX + 1).to_le_bytes(), [0; 8], [0; 8]].concat();
    assert_eq!(ChunkPos::decode(&past), Err(WireError::BadValue));

    let ground = Ground {
        height: -2,
        biome: Some(BiomeId::new(5)),
        water: Some(1),
        surface: BlockId::new(9),
    };
    let below: &[u8] = &[0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    check(
        &ground,
        &[below, &[1, 5, 0], &[1, 1, 0, 0, 0, 0, 0, 0, 0], &[9, 0]],
    );
    let dry = Ground {
        biome: None,
        water: None,
        ..ground
    };
    check(&dry, &[below, &[0], &[0], &[9, 0]]);

    // The columns go x fastest, then z: the second is at (1, 0).
    let columns = ChunkGround::new(|x, z| match (x, z) {
        (0, 0) => ground,
        (1, 0) => dry,
        _ => Ground {
            height: i64::from(z),
            ..dry
        },
    });
    let bytes = encoded(&columns);
    assert_eq!(bytes.len(), 12 * 1024);
    let low = [0xFE, 0xFF, 0xFF, 0xFF];
    assert_eq!(
        bytes[..12],
        [&low[..], &[1, 0, 0, 0], &[5, 0], &[9, 0]].concat()
    );
    let none = [&[0, 0, 0, 0x80][..], &[0xFF, 0xFF], &[9, 0]].concat();
    assert_eq!(bytes[12..24], [&low[..], &none].concat());
    assert_eq!(bytes[12 * 32..][..12], [&[1, 0, 0, 0][..], &none].concat());
    assert_eq!(ChunkGround::decode(&bytes), Ok(columns));
    assert_eq!(ChunkGround::decode(&bytes[1..]), Err(WireError::Truncated));
}

#[test]
fn what_a_stage_made_of_its_chunk() {
    check(&StageReply::Untouched, &[&[0]]);
    check(&StageReply::Filled(BlockId::new(0x0201)), &[&[1, 1, 2]]);
    assert_eq!(StageReply::decode(&[3]), Err(WireError::BadTag));

    let blocks: Vec<u8> = (0..65_536_u32).map(|n| (n % 251) as u8).collect();
    let reply = StageReply::Blocks(blocks.clone());
    let bytes = encoded(&reply);
    assert_eq!((bytes[0], &bytes[1..]), (2, &blocks[..]));
    assert_eq!(StageReply::decode(&bytes), Ok(reply));
    assert_eq!(
        StageReply::decode(&bytes[..65_536]),
        Err(WireError::Truncated)
    );
    let longer = [&bytes[..], &[0]].concat();
    assert_eq!(StageReply::decode(&longer), Err(WireError::TrailingBytes));
}

#[test]
fn a_grid_and_the_ground_of_its_columns() {
    let grid = Grid {
        x: -1,
        z: 2,
        step: 8,
        columns: 0x0102,
        rows: 3,
    };
    check(
        &grid,
        &[
            &[0xFF; 8],
            &[2, 0, 0, 0, 0, 0, 0, 0],
            &[8, 0, 0, 0],
            &[2, 1, 0, 0],
            &[3, 0, 0, 0],
        ],
    );
    let under = Ground {
        height: -2,
        biome: Some(BiomeId::new(5)),
        water: Some(1),
        surface: BlockId::new(9),
    };
    let dry = Ground {
        height: 3,
        biome: None,
        water: None,
        surface: BlockId::new(0x0201),
    };
    let bytes = encoded(&Grounds(vec![under, dry]));
    // As in a `ChunkGround`.
    let expected: [&[u8]; 6] = [
        &[0xFE, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0],
        &[5, 0, 9, 0],
        &[3, 0, 0, 0],
        &[0, 0, 0, 0x80],
        &[0xFF, 0xFF],
        &[1, 2],
    ];
    assert_eq!(bytes, expected.concat());
    let back = |bytes: &[u8]| Grounds::decode(bytes).map(|Grounds(grounds)| grounds);
    assert_eq!(back(&bytes), Ok(vec![under, dry]));
    assert_eq!(back(&[]), Ok(Vec::new()));
    // Cut between two columns it is shorter: whoever asked knows how many.
    assert_eq!(back(&bytes[..12]), Ok(vec![under]));
    for len in (0..24).filter(|len| len % 12 != 0) {
        assert_eq!(back(&bytes[..len]), Err(WireError::Truncated), "{len}");
    }
}

#[test]
fn a_piece_of_a_region() {
    let request = ((-1_i32, 2_i32), 0x0102_u32);
    check(&request, &[&[0xFF; 4], &[2, 0, 0, 0], &[2, 1, 0, 0]]);
    let region: Vec<u8> = (0..=255).collect();
    let part = MapPart::new(&region, 253);
    let bytes = encoded(&Some(part.clone()));
    assert_eq!(bytes, [1, 0, 1, 0, 0, 253, 254, 255]);
    assert_eq!(Option::decode(&bytes), Ok(Some(part)));
    for len in 1..5 {
        assert_eq!(
            Option::<MapPart>::decode(&bytes[..len]),
            Err(WireError::Truncated)
        );
    }
    // The bytes have no count, so a cut among them is a shorter piece, whose rest
    // is asked for again.
    let cut = Option::<MapPart>::decode(&bytes[..6]).unwrap().unwrap();
    assert_eq!((cut.len, cut.bytes), (256, vec![253]));
    // At the end, past it, and of nothing.
    for (region, from) in [(&region[..], 256), (&region[..], u32::MAX), (&[], 0)] {
        let part = MapPart::new(region, from);
        assert_eq!((part.len as usize, part.bytes), (region.len(), Vec::new()));
    }
}

#[test]
fn what_a_stage_made_of_the_ground_of_a_column() {
    struct Nothing;

    impl crate::ShapeHost for Nothing {
        fn given(&self) -> ChunkGround {
            unreachable!("not asked for");
        }

        fn map(&self, _: i32, _: i32, _: u32) -> Option<MapPart> {
            None
        }
    }

    let untouched = crate::ShapeColumn::new(&Nothing, [0, 0]).into_reply();
    check(&untouched, &[&[0]]);
    assert_eq!(ShapeReply::decode(&[2]), Err(WireError::BadTag));

    let mut column = crate::ShapeColumn::new(&Nothing, [0, 0]);
    column.set(1, 0, -2, Some(BlockId::new(0x0201)));
    // Air is a block that is named, and not the land's own.
    column.set(9, 0, 7, Some(BlockId::AIR));
    column.set(31, 31, i64::MAX, None);
    let reply = column.into_reply();
    let bytes = encoded(&reply);
    // A tag, two bits, a height and a block for each of 1024 columns.
    assert_eq!(bytes.len(), 1 + 2 * 128 + 4 * 1024 + 2 * 1024);
    let (named, heights, blocks) = (1 + 128, 1 + 256, 1 + 256 + 4096);
    let mut expected = vec![0; bytes.len()];
    expected[0] = 1;
    expected[1..3].copy_from_slice(&[0b10, 0b10]);
    expected[1 + 127] = 0x80;
    expected[named..named + 2].copy_from_slice(&[0b10, 0b10]);
    expected[heights + 4..heights + 8].copy_from_slice(&[0xFE, 0xFF, 0xFF, 0xFF]);
    expected[heights + 36] = 7;
    expected[blocks - 4..blocks].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x7F]);
    expected[blocks + 2..blocks + 4].copy_from_slice(&[1, 2]);
    assert!(bytes == expected);
    let back = ShapeReply::decode(&bytes).expect("it decodes");
    assert!(back == reply);
    let set: Vec<_> = back.set().collect();
    assert_eq!(
        set,
        [
            ([1, 0], -2, Some(BlockId::new(0x0201))),
            ([9, 0], 7, Some(BlockId::AIR)),
            ([31, 31], i32::MAX, None),
        ]
    );
    for len in 0..bytes.len() {
        assert_eq!(ShapeReply::decode(&bytes[..len]), Err(WireError::Truncated));
    }
    let longer = [&bytes[..], &[0]].concat();
    assert_eq!(ShapeReply::decode(&longer), Err(WireError::TrailingBytes));
    // Something where a clear bit leaves it out: a block named for a column that
    // is not set, a height of one, and a block that the bits do not name.
    for (at, byte) in [(named, 0b11), (heights, 1), (blocks + 2 * 1023, 1)] {
        let mut damaged = bytes.clone();
        damaged[at] = byte;
        assert_eq!(ShapeReply::decode(&damaged), Err(WireError::BadValue));
    }
}

#[test]
fn a_texture_crosses_without_its_path() {
    let with_path = TextureDef {
        name: "t:t".to_owned(),
        png: vec![1],
        path: Some("/etc/passwd".to_owned()),
    };
    let bytes = encoded(&with_path);
    assert_eq!(
        bytes,
        [&[3, 0, 0, 0], &b"t:t"[..], &[1, 0, 0, 0, 1]].concat()
    );
    assert_eq!(TextureDef::decode(&bytes).unwrap().path, None);
}

#[test]
fn the_options() {
    check(
        &Options::new().with("a", "bc"),
        &[&[1, 0, 0, 0, 1, 0, 0, 0], b"a", &[2, 0, 0, 0], b"bc"],
    );
}

#[test]
fn what_the_operations_take_and_give() {
    check(
        &vec![(pos(), BlockId::new(2))],
        &[&[1, 0, 0, 0], POS[0], POS[1], POS[2], &[2, 0]],
    );
    check(
        &Ray {
            origin: Vec3::ZERO,
            direction: Vec3::new(1.0, 0.0, 0.0),
            reach: 2.0,
        },
        &[&ZERO, &ZERO, &ZERO, &ONE, &ZERO, &ZERO, &TWO],
    );
    check(
        &Some(RayHit {
            block: pos(),
            before: None,
            distance: 0.5,
        }),
        &[&[1], POS[0], POS[1], POS[2], &[0], &HALF],
    );
    check(
        &BoxMove {
            position: Vec3::X,
            size: Vec3::ONE,
            motion: Vec3::ZERO,
        },
        &[&ONE, &ZERO, &ZERO, &ONE, &ONE, &ONE, &ZERO, &ZERO, &ZERO],
    );
    check(
        &Moved {
            position: Vec3::Y,
            stopped_x: false,
            stopped_y: true,
            stopped_z: false,
            on_ground: true,
            start: MoveStart::NotLoaded,
        },
        &[&ZERO, &ONE, &ZERO, &[0, 1, 0, 1, 2]],
    );
    for (start, tag) in [
        (MoveStart::Free, 0),
        (MoveStart::InsideBlock, 1),
        (MoveStart::NotLoaded, 2),
        (MoveStart::Invalid, 3),
    ] {
        check(&start, &[&[tag]]);
    }
    check(
        &(
            WorldGenDef {
                seed: 1,
                land: Land::Hills(TerrainDef {
                    base_height: 1.0,
                    amplitude: 2.0,
                    wavelength: 0.5,
                    octaves: 3,
                    roughness: 1.0,
                    soil_depth: 4,
                    surface: BlockId::new(1),
                    soil: BlockId::new(2),
                    rock: BlockId::new(3),
                }),
                stages: Vec::new(),
            },
            StreamArea {
                center: pos(),
                radius: 5,
            },
        ),
        &[
            &[1, 0, 0, 0, 0, 0, 0, 0],
            &[0],
            &ONE,
            &TWO,
            &HALF,
            &[3],
            &ONE,
            &[4, 1, 0, 2, 0, 3, 0],
            // No stage.
            &ZERO,
            POS[0],
            POS[1],
            POS[2],
            &[5, 0, 0, 0],
        ],
    );
    check(
        &SoundPlay {
            sound: SoundId::new(1),
            position: Vec3::Z,
            volume: 0.5,
            pitch: 2.0,
        },
        &[&[1, 0], &ZERO, &ZERO, &ONE, &HALF, &TWO],
    );
}

#[test]
fn the_errors() {
    let id = BlockId::new(9);
    check(&EditError::UnknownBlock(id), &[&[0, 9, 0]]);
    check(
        &EditError::NotLoaded(pos()),
        &[&[1], POS[0], POS[1], POS[2]],
    );
    check(&StreamError::UnknownBlock(id), &[&[0, 9, 0]]);
    check(&StreamError::RadiusTooLarge, &[&[1]]);
    check(&StreamError::NoBiomes, &[&[2]]);
    check(&StreamError::Stage(StageId::new(9)), &[&[3, 9]]);
    check(&PlayError::UnknownSound(SoundId::new(9)), &[&[0, 9, 0]]);
    check(&PlayError::NotFinite, &[&[1]]);
    check(&RestoreError("no".to_owned()), &[&[2, 0, 0, 0], b"no"]);

    let name = || "n".to_owned();
    let named: [&[u8]; 2] = [&[1, 0, 0, 0], b"n"];
    for (error, tag) in [
        (SetupError::InvalidName(name()), 0),
        (SetupError::DuplicateName(name()), 1),
        (SetupError::ReservedNamespace(name()), 2),
        (SetupError::InvalidRange(name()), 5),
        (SetupError::UnknownTexture(name()), 10),
        (SetupError::UnknownBlock(name()), 12),
        (SetupError::TreeTooLarge(name()), 14),
        (SetupError::TooManyValues(name()), 16),
        (SetupError::InvalidValue(name()), 17),
        (SetupError::InvalidMap(name()), 19),
        (SetupError::InvalidGround(name()), 20),
    ] {
        check(&error, &[&[tag], named[0], named[1]]);
    }
    check(&SetupError::DuplicateButton(Button::C), &[&[3, 2]]);
    for (error, tag) in [
        (SetupError::TooManyActions, 4),
        (SetupError::TooManyParams, 6),
        (SetupError::TooManyBlocks, 7),
        (SetupError::TooManyTextures, 8),
        (SetupError::TooManySounds, 9),
        (SetupError::TooManyBiomes, 11),
        (SetupError::TooManyTrees, 13),
        (SetupError::TooManyStages, 15),
        (SetupError::NoStages, 18),
    ] {
        check(&error, &[&[tag]]);
    }
}

#[test]
fn an_order_and_why_it_is_refused() {
    let from = pos();
    let zeros = [0_u8; 24];
    let boxed = Shape::Box {
        from,
        to: WorldPos::new(0, 0, 0),
    };
    check(&boxed, &[&[0], POS[0], POS[1], POS[2], &zeros]);
    let ball = Shape::Ball {
        center: from,
        radius: 0x0102_0304,
    };
    check(&ball, &[&[1], POS[0], POS[1], POS[2], &[4, 3, 2, 1]]);
    let listed = vec![BlockId::AIR, BlockId::new(0x0201)];
    let list: &[u8] = &[2, 0, 0, 0, 0, 0, 1, 2];
    check(&Over::Any, &[&[0]]);
    check(&Over::Only(listed.clone()), &[&[1], list]);
    check(&Over::Except(Vec::new()), &[&[2], &ZERO]);
    let order = Fill {
        shape: ball,
        block: BlockId::new(3),
        over: Over::Except(listed),
    };
    check(
        &order,
        &[
            &[1],
            POS[0],
            POS[1],
            POS[2],
            &[4, 3, 2, 1],
            &[3, 0],
            &[2],
            list,
        ],
    );
    check(&FillError::UnknownBlock(BlockId::new(5)), &[&[0, 5, 0]]);
    check(&FillError::TooLarge, &[&[1]]);
    assert_eq!(Shape::decode(&[2]), Err(WireError::BadTag));
    assert_eq!(Over::decode(&[3]), Err(WireError::BadTag));
    assert_eq!(FillError::decode(&[2]), Err(WireError::BadTag));
}

#[test]
fn a_number_keeps_its_bits() {
    for bits in [f32::NAN.to_bits() | 1, (-0.0_f32).to_bits(), u32::MAX] {
        let back = f32::decode(&encoded(&f32::from_bits(bits))).unwrap();
        assert_eq!(back.to_bits(), bits);
    }
}

#[test]
fn bytes_that_are_no_value_are_refused_by_what_is_wrong() {
    assert_eq!(bool::decode(&[2]), Err(WireError::BadTag));
    assert_eq!(Option::<u8>::decode(&[2, 0]), Err(WireError::BadTag));
    assert_eq!(Result::<u8, u8>::decode(&[2, 0]), Err(WireError::BadTag));
    assert_eq!(Button::decode(&[66]), Err(WireError::BadTag));
    assert_eq!(MoveStart::decode(&[4]), Err(WireError::BadTag));
    assert_eq!(EditError::decode(&[2]), Err(WireError::BadTag));
    assert_eq!(StreamError::decode(&[4]), Err(WireError::BadTag));
    assert_eq!(PlayError::decode(&[2]), Err(WireError::BadTag));
    assert_eq!(SetupError::decode(&[21]), Err(WireError::BadTag));
    assert_eq!(String::decode(&[1, 0, 0, 0, 0xFF]), Err(WireError::NotUtf8));
    assert_eq!(TickRate::decode(&[0, 0, 0, 0]), Err(WireError::BadValue));
    assert_eq!(TickRate::decode(&[241, 0, 0, 0]), Err(WireError::BadValue));
    // Counts far past the bytes, which must reserve nothing.
    let huge = [0xFF; 4];
    assert_eq!(String::decode(&huge), Err(WireError::Truncated));
    assert_eq!(Vec::<WorldPos>::decode(&huge), Err(WireError::Truncated));
    assert_eq!(Declarations::decode(&huge), Err(WireError::Truncated));
}
