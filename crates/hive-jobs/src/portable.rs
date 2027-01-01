//! Jobs that are data, so that they can run in another copy of the program
//! (ADR 0043).

/// A job that can run in another copy of the program (ADR 0043): a type that
/// runs, and that turns itself and its output into bytes and back.
///
/// Submitted with [`JobGroup::submit_portable`](crate::JobGroup::submit_portable).
/// The rules of a job hold (see the [crate docs](crate)): it is pure and short.
/// Its code must also not call the browser (no clock, no log, no `web-sys`),
/// which a copy of the program cannot reach, except through the imports that
/// [`Jobs::with_worker_script`](crate::Jobs::with_worker_script) answers. What
/// many jobs need can be shared instead of encoded in each
/// ([`Jobs::share`](crate::Jobs::share)).
///
/// The bytes live inside one running program: they are no format, have no
/// version and are never stored or sent elsewhere. A decoded job must give the
/// same output as the one encoded, and a decoded output must equal the output
/// encoded. No byte is made where a job runs in place, so only a test notices a
/// wrong encoding there.
pub trait PortableJob: Send + 'static {
    /// What the job returns.
    type Output: Send + 'static;

    /// Does the work.
    fn run(&self) -> Self::Output;

    /// Appends the job to `out`, keeping what is already there.
    fn encode(&self, out: &mut Vec<u8>);

    /// The job that [`PortableJob::encode`] wrote as `bytes`.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` of this type did not write.
    fn decode(bytes: &[u8]) -> Self;

    /// Appends `output` to `out`, keeping what is already there.
    fn encode_output(output: &Self::Output, out: &mut Vec<u8>);

    /// The output that [`PortableJob::encode_output`] wrote as `bytes`.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode_output` of this type did not write.
    fn decode_output(bytes: &[u8]) -> Self::Output;
}
