//! The module's side of the boundary (ADR 0033), built for `wasm32` alone:
//! what the exports of [`module!`](crate::module) call into, and the imports
//! that carry [`Host`](crate::Host) to the engine. Only that macro uses it.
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
    Frame, Game, KnownNames, Op, Options, PresentInput, Setup, TickInput, TickRate, World,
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
        pub(super) fn panic(req: *const u8, len: usize, reply: *mut u8, cap: usize) -> usize;
    }
}

/// How [`Remote`] sends: the import of `op`, with room for its largest reply.
fn send(op: Op, request: &[u8], reply: &mut Vec<u8>) {
    let import = match op {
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
    reply.clear();
    reply.resize(op.max_reply(), 0);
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

thread_local! {
    /// The request of an export, and then its reply.
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// The game, from `hive_init` on.
    static GAME: RefCell<Option<Box<dyn Game>>> = const { RefCell::new(None) };
    static ENGINE: RefCell<Engine> = RefCell::new(Remote::new(send));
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
/// the reply is what it declared, or its error.
///
/// # Panics
///
/// If the request does not decode, or the game panics.
pub fn init(create: fn(&Options) -> Box<dyn Game>, len: u32) -> u32 {
    report_panics();
    let (options, (rate, known)): (Options, (TickRate, KnownNames)) = request(len);
    let mut game = create(&options);
    let mut setup = Setup::with_known(rate, &known);
    let result = game.init(&mut setup).map(|()| setup.into_declarations());
    GAME.set(Some(game));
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
