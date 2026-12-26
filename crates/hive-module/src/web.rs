//! The web build, which runs no module until M12b: the same names as `native`,
//! and no value of either type.

use std::convert::Infallible;
use std::marker::PhantomData;

use crate::{Imports, ModuleError};

/// A compiled module. The web build cannot make one yet.
#[derive(Clone, Debug)]
pub struct Module(Infallible);

impl Module {
    /// Compiles the bytes of a module.
    ///
    /// # Errors
    ///
    /// Always [`ModuleError::Unsupported`].
    pub fn compile(_wasm: &[u8]) -> Result<Self, ModuleError> {
        Err(ModuleError::Unsupported)
    }
}

/// One running copy of a [`Module`]. The web build has none.
pub struct Instance<I> {
    never: Infallible,
    imports: PhantomData<I>,
}

impl<I: Imports> Instance<I> {
    /// Instantiates `module`. There is no module to give it.
    ///
    /// # Errors
    ///
    /// None: it cannot be called.
    pub fn new(
        module: &Module,
        _names: &'static [&'static str],
        _imports: I,
    ) -> Result<Self, ModuleError> {
        match module.0 {}
    }

    /// Calls an export. There is no instance to call it on.
    ///
    /// # Errors
    ///
    /// None: it cannot be called.
    pub fn call(
        &mut self,
        _export: &str,
        _request: &[u8],
        _reply: &mut Vec<u8>,
    ) -> Result<(), ModuleError> {
        match self.never {}
    }

    /// Calls an export that gives a number. There is no instance to call it on.
    ///
    /// # Errors
    ///
    /// None: it cannot be called.
    pub fn number(&mut self, _export: &str) -> Result<u32, ModuleError> {
        match self.never {}
    }

    /// What answers the imports. There is no instance that has them.
    pub fn imports(&mut self) -> &mut I {
        match self.never {}
    }
}
