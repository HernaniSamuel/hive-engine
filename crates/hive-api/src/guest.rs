//! The module's side of the boundary (ADR 0033), built for `wasm32` alone:
//! what the exports of [`module!`](crate::module) call into, and the imports
//! that carry [`Host`](crate::Host), [`StageHost`](crate::StageHost),
//! [`MapHost`](crate::MapHost) and [`ShapeHost`](crate::ShapeHost) to the engine.
//! Only that macro uses it.
//!
//! The requests and replies of the exports share one buffer, which the engine
//! fills and reads between calls. The calls of the imports have buffers of
//! their own, in a [`Remote`] kept for their allocations. A module has one
//! thread, so all of it is thread-local.

use std::cell::RefCell;
use std::ptr;

use crate::remote::Remote;
use crate::wire::Wire;
use crate::{
    BlockId, ChunkPos, Frame, Game, KnownNames, MapRegion, Op, Options, PresentInput, Setup,
    SetupError, ShapeColumn, StageChunk, StageId, StageOp, StageWorld, Stages, TickInput, TickRate,
    World,
};

/// The engine's imports, under the module `hive`. Each takes the request and
/// the room for the reply and gives the reply's length.
mod imports {
    #[link(wasm_import_module = "hive")]
    unsafe extern "C" {
        pub(super) fn block(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn set_blocks(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn is_loaded(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn raycast(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn move_box(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn stream(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn play_sound(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn setting(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn set_settings(req: *const u8, len: usize, reply: *mut u8, cap: usize)
        -> usize;
        pub(super) fn fill(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn stage_blocks(req: *const u8, len: usize, reply: *mut u8, cap: usize)
        -> usize;
        pub(super) fn stage_ground(req: *const u8, len: usize, reply: *mut u8, cap: usize)
        -> usize;
        pub(super) fn stage_chunk_ground(
            req: *const u8,
            len: usize,
            reply: *mut u8,
            cap: usize,
        ) -> usize;
        pub(super) fn stage_map(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn stage_land(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn stage_given(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
        pub(super) fn panic(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
    }
}

/// An import: the request and its length, the room for the reply and its size.
type Import = unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> usize;

/// How [`Remote`] sends an operation of the world: the import of `op`.
fn send(op: Op, request: &[u8], reply: &mut Vec<u8>) {
    let import: Import = match op {
        Op::Block => imports::block,
        Op::SetBlocks => imports::set_blocks,
        Op::IsLoaded => imports::is_loaded,
        Op::Raycast => imports::raycast,
        Op::MoveBox => imports::move_box,
        Op::Stream => imports::stream,
        Op::PlaySound => imports::play_sound,
        Op::Setting => imports::setting,
        Op::SetSettings => imports::set_settings,
        Op::Fill => imports::fill,
    };
    ask(import, op.max_reply(), request, reply);
}

/// [`send`] for an operation of a stage.
fn send_stage(op: StageOp, request: &[u8], reply: &mut Vec<u8>) {
    let import: Import = match op {
        StageOp::Blocks => imports::stage_blocks,
        StageOp::Ground => imports::stage_ground,
        StageOp::ChunkGround => imports::stage_chunk_ground,
        StageOp::Map => imports::stage_map,
        StageOp::Land => imports::stage_land,
        StageOp::Given => imports::stage_given,
    };
    ask(import, op.max_reply(), request, reply);
}

/// Calls `import`, one of [`imports`], with `request`, and leaves its reply, of
/// at most `room` bytes, in `reply`.
fn ask(import: Import, room: usize, request: &[u8], reply: &mut Vec<u8>) {
    reply.clear();
    reply.resize(room, 0);
    // SAFETY: both pointers are of live buffers of the lengths given, and the
    // engine reads the request and writes at most `capacity` bytes of reply,
    // holding neither after it returns.
    let len = unsafe {
        import(
            request.as_ptr(),
            request.len(),
            reply.as_mut_ptr(),
            reply.len(),
        )
    };
    reply.truncate(len);
}

type Engine = Remote<fn(Op, &[u8], &mut Vec<u8>)>;
type StageEngine = Remote<fn(StageOp, &[u8], &mut Vec<u8>)>;

thread_local! {
    /// The request of an export, and then its reply.
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// The game, from `hive_init` on.
    static GAME: RefCell<Option<Box<dyn Game>>> = const { RefCell::new(None) };
    static ENGINE: RefCell<Engine> = RefCell::new(Remote::new(send));
    /// The code of the game's stages, from `hive_init` on, if it declared any.
    static STAGES: RefCell<Option<Box<dyn Stages>>> = const { RefCell::new(None) };
    /// The side of each declared stage's map, from `hive_init` on: the engine does
    /// not say it again with each region.
    static SIDES: RefCell<Vec<Option<u16>>> = const { RefCell::new(Vec::new()) };
    static STAGE_ENGINE: StageEngine = Remote::new(send_stage);
}

/// Sends the engine the message and place of a panic, before the trap.
fn report_panics() {
    std::panic::set_hook(Box::new(|info| {
        let message = info.to_string();
        // SAFETY: the pointer and length are of `message`, which lives through
        // the call; there is no reply, so no room is given for one.
        unsafe {
            imports::panic(message.as_ptr(), message.len(), ptr::null_mut(), 0);
        }
    }));
}

/// The request of `len` bytes in the buffer.
///
/// # Panics
///
/// If it does not decode: the engine wrote it, so the two sides disagree.
fn request<T: Wire>(len: u32) -> T {
    BUFFER.with_borrow(|buffer| {
        T::decode(&buffer[..len as usize]).expect("the engine's request decodes")
    })
}

/// Puts the reply in the buffer, and returns its length.
fn reply(value: &impl Wire) -> u32 {
    BUFFER.with_borrow_mut(|buffer| {
        buffer.clear();
        value.encode(buffer);
        buffer.len() as u32
    })
}

/// Runs `f` on the game.
///
/// # Panics
///
/// Before `hive_init`.
fn with_game<R>(f: impl FnOnce(&mut dyn Game) -> R) -> R {
    GAME.with_borrow_mut(|game| f(game.as_deref_mut().expect("hive_init ran")))
}

/// `hive_buffer`: the address of the buffer, made to hold at least `len` bytes.
pub fn buffer(len: u32) -> u32 {
    BUFFER.with_borrow_mut(|buffer| {
        if buffer.len() < len as usize {
            buffer.resize(len as usize, 0);
        }
        buffer.as_mut_ptr() as usize as u32
    })
}

/// `hive_init`: makes the game from the options and runs its `init` at the tick
/// rate, with the names the world already knows (ADR 0036), all in the request;
/// the reply is what it declared, or its error. Of a game that declared a stage,
/// the code of its stages is kept for `hive_stage`, `hive_map` and `hive_shape`.
///
/// # Panics
///
/// If the request does not decode, or the game panics.
pub fn init(create: fn(&Options) -> Box<dyn Game>, len: u32) -> u32 {
    report_panics();
    let (options, (rate, known)): (Options, (TickRate, KnownNames)) = request(len);
    let mut game = create(&options);
    let mut setup = Setup::with_known(rate, &known);
    let result = game.init(&mut setup).and_then(|()| {
        let declared = setup.into_declarations();
        if !declared.stages.is_empty() {
            STAGES.set(Some(game.stages().ok_or(SetupError::NoStages)?));
            SIDES.set(declared.stages.iter().map(|stage| stage.map).collect());
        }
        Ok(declared)
    });
    GAME.set(Some(game));
    reply(&result)
}

/// Runs `f` on the code of the game's stages.
///
/// # Panics
///
/// Before `hive_init`, or if the game declared no stage.
fn with_stages<R>(f: impl FnOnce(&mut dyn Stages) -> R) -> R {
    STAGES.with_borrow_mut(|stages| f(stages.as_deref_mut().expect("the game declared a stage")))
}

/// `hive_stages`: tells the code of the stages the world in the request, before
/// the chunks of it.
///
/// # Panics
///
/// As [`with_stages`], if the request does not decode, or if the game panics.
pub fn stages(len: u32) -> u32 {
    let world: StageWorld = request(len);
    with_stages(|stages| stages.start(&world));
    reply(&())
}

/// `hive_stage`: runs the stage in the request on the chunk in it, given with the
/// stage's seed there and the one block it is made of, if it is; the reply is
/// what the stage made of it.
///
/// # Panics
///
/// As [`stages`].
pub fn stage(len: u32) -> u32 {
    let (id, (position, (seed, uniform))): (StageId, (ChunkPos, (u64, Option<BlockId>))) =
        request(len);
    let result = STAGE_ENGINE.with(|engine| {
        let mut chunk = StageChunk::new(engine, position, seed, uniform);
        with_stages(|stages| stages.run(id, &mut chunk));
        chunk.into_reply()
    });
    reply(&result)
}

/// `hive_map`: plans the region in the request of the map of the stage in it; the
/// region's bytes are the whole reply.
///
/// # Panics
///
/// As [`stages`], or if the stage declared no map.
pub fn map(len: u32) -> u32 {
    let (id, (x, z)): (StageId, (i64, i64)) = request(len);
    let side = SIDES.with_borrow(|sides| sides[id.index()]);
    let side = side.expect("the stage declared a map");
    let bytes = STAGE_ENGINE.with(|engine| {
        let region = MapRegion::new(engine, [x, z], side);
        with_stages(|stages| stages.map(id, &region))
    });
    let len = bytes.len() as u32;
    BUFFER.set(bytes);
    len
}

/// `hive_shape`: has the stage in the request shape the ground of the chunk column
/// in it; the reply is what it set.
///
/// # Panics
///
/// As [`stages`].
pub fn shape(len: u32) -> u32 {
    let (id, (x, z)): (StageId, (i64, i64)) = request(len);
    let result = STAGE_ENGINE.with(|engine| {
        let mut column = ShapeColumn::new(engine, [x, z]);
        with_stages(|stages| stages.shape(id, &mut column));
        column.into_reply()
    });
    reply(&result)
}

/// `hive_tick`: one tick with the request's input, over the engine's world.
///
/// # Panics
///
/// Before `hive_init`, if the request does not decode, or if the game panics.
pub fn tick(len: u32) -> u32 {
    let input: TickInput = request(len);
    with_game(|game| {
        ENGINE.with_borrow_mut(|engine| game.tick(&input, &mut World::new(engine)));
    });
    reply(&())
}

/// `hive_present`: the frame the game shows for the request's input.
///
/// # Panics
///
/// As [`tick`].
pub fn present(len: u32) -> u32 {
    let input: PresentInput = request(len);
    let mut frame = Frame::default();
    with_game(|game| game.present(&input, &mut frame));
    reply(&frame)
}

/// `hive_save`: the game's state, its bytes being the whole reply.
///
/// # Panics
///
/// Before `hive_init`, or if the game panics.
pub fn save(_len: u32) -> u32 {
    BUFFER.with_borrow_mut(|buffer| {
        buffer.clear();
        with_game(|game| game.save(buffer));
        buffer.len() as u32
    })
}

/// `hive_restore`: gives the game the state that is the whole request.
///
/// # Panics
///
/// As [`tick`].
pub fn restore(len: u32) -> u32 {
    let result =
        BUFFER.with_borrow(|buffer| with_game(|game| game.restore(&buffer[..len as usize])));
    reply(&result)
}
