# 0037. A page fetches its game's module and follows new builds of it

Status: Accepted
Date: 2026-12-26

## Context

On desktop the launcher builds the game's module, watches its sources and sends each
build to `hive::run_module` (ADR 0035, 0036). A page has no files and runs no cargo.
Today `trunk serve` rebuilds the web program, which contains the game, and reloads the
page, so the game starts again from its save. M12b wants what desktop has: the open
game takes the new code, and a compile error shows on the panel.

Measured on the development machine, debug build: 5.1 s for Trunk to rebuild after a
change of the game, linked into the program; 2.2 to 2.4 s from the save to the new
module being served, when the program does not contain the game and Trunk runs a hook
that builds the module. About 2 s of it is Trunk's own work.

## Decision

**The web program does not contain the game.** It fetches the module's file, the same
one desktop loads, from beside the page, and plays it. If that fails, the page says why.
`hive::run` still runs a linked game on the web, for a game that wants that.

**New builds are announced by a file beside the module**, the *build file*, text in
UTF-8:

```
hive-build 1
<the page's version>
<the module's version>
<why the last build failed, any number of lines; nothing if it did not>
```

The versions are opaque; a changed one means a changed page or module. The engine reads
the file as it starts and then twice a second. While its text stays the same nothing
happens. When it changes, a new page version reloads the page, an error goes to the
panel, and anything else fetches the module and swaps it as ADR 0036 says: also when only
an error went away and the module is the one that runs, which is how the panel learns of
it. Text without the first line is no build file, since development servers answer an
unknown address with the page itself. A page that finds none in its first two looks never
looks again, so a published site, which has none, is not polled.

**Trunk stays the development server.** A hook of its build, a Node script of the
sandbox, builds the module and writes both files. After a failed build it keeps the last
good module and writes the error. Trunk's own page reload is turned off, since it would
reload for every change of the game. The hook leaves out the module's debug information,
4.8 of the 5.3 MB of a debug build; the code is what desktop loads.

**The launcher may differ by platform**, in one place: which of its two halves is built,
the desktop's, with the command line and cargo, or the page's. It joins the places where
ARCHITECTURE.md allows such a `cfg`.

## Consequences

- One command, `trunk serve`, as before, and any tool that writes two files can take
  Trunk's place.
- A save of the game no longer rebuilds the web program, and a visitor does not
  download the game twice.
- The page learns of a build only when it ends, so the panel never says "building".
- A published site must hold the module beside the page. The browser is told to check
  for a newer one at every start, so an old program and a new module do not mix for long;
  if they do, the page says that the ABI's number differs or which import is missing (ADR
  0033).
- **Chrome does not start a module above 8 MiB on the page's thread**, textures and sounds
  included, and the page or the panel then says so. The sandbox's has 0.6 MB. A larger
  game needs its assets outside the module or an instance made asynchronously, which
  would change how a swap is prepared; the phase "Mods and entities", which loads
  several modules, decides.
- Opening a published page logs two failed requests, for the build file.
- An engine that panicked no longer follows the file: the page is reloaded by hand.
- Several modules (the phase "Mods and entities") need one version each, a new number on
  the first line.

## Alternatives considered

- **A development server in the launcher:** saves Trunk's 2 s and could announce a build
  as it begins, but it is an HTTP server of ours to maintain, and changes of the engine
  would not rebuild the page.
- **Only the module, no build file:** less code, but compile errors stay in the terminal.
- **Trunk's WebSocket messages:** pushed, not polled, but an internal protocol of
  Trunk's, sent for every build alike.
- **Keeping the linked game as a fallback:** the program is rebuilt at every change of the
  game, and a broken module could go unnoticed.
