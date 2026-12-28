//! [`Host`] as the module's side has it: each operation encodes its arguments,
//! sends them and decodes the reply that [`dispatch`](crate::dispatch) wrote
//! (ADR 0033).
//!
//! What carries the bytes is a function: the imports in a module (`guest`), and
//! [`dispatch`](crate::dispatch) itself in the tests, which join the two sides
//! with no WebAssembly. It is built for those two alone.

use std::cell::RefCell;

use crate::wire::{Wire, encode_slice};
use crate::{
    BlockId, BoxMove, EditError, Fill, FillError, Host, Moved, Op, PlayError, Ray, RayHit, Setting,
    SettingError, SoundPlay, StreamArea, StreamError, WorldGenDef, WorldPos,
};

/// The engine at the other end of `send`, which takes an operation and its
/// request and writes the reply.
pub(crate) struct Remote<F>(RefCell<Link<F>>);

/// The function and the buffers it is called with, kept for their allocations.
struct Link<F> {
    send: F,
    request: Vec<u8>,
    reply: Vec<u8>,
}

impl<F: FnMut(Op, &[u8], &mut Vec<u8>)> Remote<F> {
    pub(crate) fn new(send: F) -> Self {
        Self(RefCell::new(Link {
            send,
            request: Vec::new(),
            reply: Vec::new(),
        }))
    }

    /// Sends what `encode` writes as the request of `op`.
    ///
    /// # Panics
    ///
    /// If the reply does not decode: the engine wrote it, so the two sides
    /// disagree, and a panic is a fault of the module.
    fn call<T: Wire>(&self, op: Op, encode: impl FnOnce(&mut Vec<u8>)) -> T {
        // A call never makes another, so the link is free.
        let link = &mut *self.0.borrow_mut();
        link.request.clear();
        encode(&mut link.request);
        (link.send)(op, &link.request, &mut link.reply);
        T::decode(&link.reply).expect("the engine's reply decodes")
    }
}

impl<F: FnMut(Op, &[u8], &mut Vec<u8>)> Host for Remote<F> {
    fn block(&self, pos: WorldPos) -> BlockId {
        self.call(Op::Block, |out| pos.encode(out))
    }

    fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError> {
        self.call(Op::SetBlocks, |out| encode_slice(edits, out))
    }

    fn fill(&mut self, fill: &Fill) -> Result<(), FillError> {
        self.call(Op::Fill, |out| fill.encode(out))
    }

    fn is_loaded(&self, pos: WorldPos) -> bool {
        self.call(Op::IsLoaded, |out| pos.encode(out))
    }

    fn raycast(&self, ray: &Ray) -> Option<RayHit> {
        self.call(Op::Raycast, |out| ray.encode(out))
    }

    fn move_box(&mut self, request: &BoxMove) -> Moved {
        self.call(Op::MoveBox, |out| request.encode(out))
    }

    fn stream(&mut self, def: &WorldGenDef, area: &StreamArea) -> Result<(), StreamError> {
        self.call(Op::Stream, |out| {
            def.encode(out);
            area.encode(out);
        })
    }

    fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError> {
        self.call(Op::PlaySound, |out| play.encode(out))
    }

    fn setting(&self, setting: Setting) -> f32 {
        self.call(Op::Setting, |out| setting.encode(out))
    }

    fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError> {
        self.call(Op::SetSettings, |out| encode_slice(values, out))
    }
}

#[cfg(test)]
mod tests;
