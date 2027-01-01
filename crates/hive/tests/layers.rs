//! Checks the dependency rule of `docs/ARCHITECTURE.md` on the real workspace.
//!
//! The rule: a crate depends only on crates in lower layers; games (layer 5)
//! use only `hive-api` and the [`GAME_LIBRARIES`] among the engine crates, and
//! `hive` in their tests;
//! launchers (layer 6) use only `hive`, `hive-api` and games; `hive-api` (the
//! boundary) depends on no HIVE crate and is a dependency only of `hive`, games
//! and launchers. It applies to every dependency kind, dev-dependencies
//! included.
//!
//! Three parts, so each can fail on its own:
//! - [`check`] is a pure function over (crate, its HIVE [`Dependency`]s) pairs,
//!   which the unit tests below feed with violating inputs;
//! - [`check_against_map`] compares the [`LAYERS`] table with the crate map
//!   of `ARCHITECTURE.md`, so neither can change alone;
//! - `workspace_follows_the_layer_rule` runs both on `cargo metadata`.
//!
//! Breaking the rule needs an ADR, never a change to [`LAYERS`] alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

/// Where a crate sits: a numbered layer, or the boundary beside them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Level(u8),
    /// `hive-api`, the only crate game modules see (contract 6).
    Boundary,
}

/// The layer of games.
const GAMES: Layer = Layer::Level(GAMES_LEVEL);
const GAMES_LEVEL: u8 = 5;

/// The layer of launchers, the programs that open a window on a game: the top
/// of the stack.
const LAUNCHERS: Layer = Layer::Level(6);

/// Every crate of the crate map of ARCHITECTURE.md, planned ones included, by
/// package name (the map's `examples/sandbox` is the package `sandbox`).
const LAYERS: &[(&str, Layer)] = &[
    ("hive-diagnostics", Layer::Level(0)),
    ("hive-jobs", Layer::Level(0)),
    ("hive-module", Layer::Level(0)),
    ("hive-noise", Layer::Level(0)),
    ("hive-world", Layer::Level(1)),
    ("hive-assets", Layer::Level(1)),
    ("hive-worldgen", Layer::Level(2)),
    ("hive-mesh", Layer::Level(2)),
    ("hive-lighting", Layer::Level(2)),
    ("hive-physics", Layer::Level(2)),
    ("hive-audio", Layer::Level(2)),
    ("hive-persistence", Layer::Level(2)),
    ("hive-platform", Layer::Level(3)),
    ("hive-render", Layer::Level(3)),
    ("hive", Layer::Level(4)),
    ("sandbox-game", Layer::Level(5)),
    ("sandbox", Layer::Level(6)),
    ("hive-api", Layer::Boundary),
];

/// The libraries for games: engine crates that a game compiles into itself and
/// that need no engine at run time (ADR 0058). Adding one needs an ADR.
const GAME_LIBRARIES: &[&str] = &["hive-noise"];

/// A HIVE crate that another depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Dependency {
    name: String,
    /// Whether only the dependant's tests, benchmarks and examples have it.
    dev_only: bool,
}

/// One way the workspace, or the table, breaks the architecture.
#[derive(Debug, PartialEq, Eq)]
enum Violation {
    /// A workspace crate has no entry in [`LAYERS`].
    MissingFromTable { krate: String },
    /// A crate depends on a crate of its own layer.
    SameLayer { krate: String, dep: String },
    /// A crate depends on a crate of a higher layer.
    Upward { krate: String, dep: String },
    /// A game or a launcher depends on an engine crate other than `hive` and
    /// `hive-api`, and, for a game, the [`GAME_LIBRARIES`].
    UsesEngineCrate { krate: String, dep: String },
    /// A game depends on `hive` outside its tests.
    GameUsesHiveOutsideTests { krate: String },
    /// `hive-api` depends on a HIVE crate.
    ApiDependsOnHive { dep: String },
    /// A crate other than `hive`, the games and the launchers depends on
    /// `hive-api`.
    ApiUsedByEngineCrate { krate: String },
    /// A crate is in the map of ARCHITECTURE.md but not in [`LAYERS`].
    MapCrateNotInTable { krate: String },
    /// A crate is in [`LAYERS`] but not in the map of ARCHITECTURE.md.
    TableCrateNotInMap { krate: String },
    /// [`LAYERS`] and the map give the crate different layers.
    LayerMismatch {
        krate: String,
        table: Layer,
        map: Layer,
    },
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFromTable { krate } => write!(
                f,
                "`{krate}` is a workspace crate but has no entry in the LAYERS table \
                 of crates/hive/tests/layers.rs (and no row in the crate map)"
            ),
            Self::SameLayer { krate, dep } => write!(
                f,
                "`{krate}` depends on `{dep}`, which is in the same layer: \
                 crates of one layer never depend on each other"
            ),
            Self::Upward { krate, dep } => write!(
                f,
                "`{krate}` depends on `{dep}`, which is in a higher layer: \
                 a crate may depend only on lower layers"
            ),
            Self::UsesEngineCrate { krate, dep } => write!(
                f,
                "`{krate}` depends on the engine crate `{dep}`: games and \
                 launchers use only `hive` and `hive-api`, and games also the \
                 libraries for games ({})",
                GAME_LIBRARIES.join(", ")
            ),
            Self::GameUsesHiveOutsideTests { krate } => write!(
                f,
                "the game `{krate}` depends on `hive` outside its tests: a game \
                 is written against `hive-api` (ADR 0035)"
            ),
            Self::ApiDependsOnHive { dep } => write!(
                f,
                "`hive-api` depends on `{dep}`: the boundary depends on no other HIVE crate"
            ),
            Self::ApiUsedByEngineCrate { krate } => write!(
                f,
                "`{krate}` depends on `hive-api`: only `hive`, games and launchers may"
            ),
            Self::MapCrateNotInTable { krate } => write!(
                f,
                "`{krate}` is in the crate map of ARCHITECTURE.md but not in the LAYERS table"
            ),
            Self::TableCrateNotInMap { krate } => write!(
                f,
                "`{krate}` is in the LAYERS table but not in the crate map of ARCHITECTURE.md"
            ),
            Self::LayerMismatch { krate, table, map } => write!(
                f,
                "`{krate}` is {table:?} in the LAYERS table but {map:?} in the crate map \
                 of ARCHITECTURE.md"
            ),
        }
    }
}

/// Checks `crates` (each with its HIVE dependencies, of every kind) against
/// `table`, and returns every violation, in the order of `crates`.
fn check(table: &[(&str, Layer)], crates: &[(String, Vec<Dependency>)]) -> Vec<Violation> {
    let layer_of = |name: &str| table.iter().find(|(n, _)| *n == name).map(|&(_, l)| l);
    let mut violations = Vec::new();
    // A missing crate is reported once, whether it is a member or a dependency.
    let mut missing = BTreeSet::new();
    let mut report_missing = |violations: &mut Vec<Violation>, name: &str| {
        if missing.insert(name.to_owned()) {
            violations.push(Violation::MissingFromTable {
                krate: name.to_owned(),
            });
        }
    };

    for (krate, deps) in crates {
        let Some(layer) = layer_of(krate) else {
            report_missing(&mut violations, krate);
            continue;
        };
        for Dependency {
            name: dep,
            dev_only,
        } in deps
        {
            let Some(dep_layer) = layer_of(dep) else {
                report_missing(&mut violations, dep);
                continue;
            };
            match (layer, dep_layer) {
                (Layer::Boundary, _) => {
                    violations.push(Violation::ApiDependsOnHive { dep: dep.clone() });
                }
                (Layer::Level(_), Layer::Boundary) => {
                    if krate != "hive" && layer != GAMES && layer != LAUNCHERS {
                        violations.push(Violation::ApiUsedByEngineCrate {
                            krate: krate.clone(),
                        });
                    }
                }
                (Layer::Level(from), Layer::Level(to)) => {
                    let violation = if to == from {
                        Some(Violation::SameLayer {
                            krate: krate.clone(),
                            dep: dep.clone(),
                        })
                    } else if to > from {
                        Some(Violation::Upward {
                            krate: krate.clone(),
                            dep: dep.clone(),
                        })
                    } else if (layer == GAMES || layer == LAUNCHERS)
                        && to < GAMES_LEVEL
                        && dep != "hive"
                        && !(layer == GAMES && GAME_LIBRARIES.contains(&dep.as_str()))
                    {
                        Some(Violation::UsesEngineCrate {
                            krate: krate.clone(),
                            dep: dep.clone(),
                        })
                    } else if layer == GAMES && dep == "hive" && !dev_only {
                        Some(Violation::GameUsesHiveOutsideTests {
                            krate: krate.clone(),
                        })
                    } else {
                        None
                    };
                    violations.extend(violation);
                }
            }
        }
    }
    violations
}

/// Compares `table` with the rows `(crate, layer)` read from the crate map.
fn check_against_map(table: &[(&str, Layer)], map: &[(String, Layer)]) -> Vec<Violation> {
    let mut violations = Vec::new();
    let table_layers: BTreeMap<&str, Layer> = table.iter().copied().collect();
    let map_layers: BTreeMap<&str, Layer> = map.iter().map(|(n, l)| (n.as_str(), *l)).collect();
    for (&krate, &map_layer) in &map_layers {
        match table_layers.get(krate) {
            None => violations.push(Violation::MapCrateNotInTable {
                krate: krate.to_owned(),
            }),
            Some(&table_layer) if table_layer != map_layer => {
                violations.push(Violation::LayerMismatch {
                    krate: krate.to_owned(),
                    table: table_layer,
                    map: map_layer,
                });
            }
            Some(_) => {}
        }
    }
    for &krate in table_layers.keys() {
        if !map_layers.contains_key(krate) {
            violations.push(Violation::TableCrateNotInMap {
                krate: krate.to_owned(),
            });
        }
    }
    violations
}

/// Reads the crate map table of ARCHITECTURE.md: the rows whose first cell is
/// a layer ("3 Presentation", "Boundary") and whose second is a crate in
/// backticks. `examples/sandbox` becomes the package name `sandbox`.
///
/// # Panics
///
/// Panics if a row has a layer cell it cannot read, which means the map's
/// format changed and this reader must change with it.
fn read_crate_map(markdown: &str) -> Vec<(String, Layer)> {
    let mut rows = Vec::new();
    for line in markdown.lines() {
        let cells: Vec<&str> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if !line.trim_start().starts_with('|') || cells.len() < 4 {
            continue;
        }
        let layer = if cells[0] == "Boundary" {
            Layer::Boundary
        } else if let Some(level) = cells[0]
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<u8>().ok())
        {
            Layer::Level(level)
        } else {
            // The header ("Layer"), the separator ("---") and other tables.
            continue;
        };
        let krate = cells[1].trim_matches('`');
        let krate = krate.strip_prefix("examples/").unwrap_or(krate);
        rows.push((krate.to_owned(), layer));
    }
    rows
}

fn report(violations: &[Violation]) -> String {
    violations
        .iter()
        .map(|v| format!("  - {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn workspace_follows_the_layer_rule() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let metadata = cargo_metadata::MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .no_deps()
        .exec()
        .expect("cargo metadata runs on the workspace");

    let members: BTreeSet<String> = metadata
        .workspace_packages()
        .iter()
        .map(|p| p.name.to_string())
        .collect();
    let crates: Vec<(String, Vec<Dependency>)> = metadata
        .workspace_packages()
        .iter()
        .map(|package| {
            // A map, because one crate can list the same dependency as normal,
            // dev and build at once: it is a test's only if every listing is.
            let mut deps = BTreeMap::new();
            for d in package
                .dependencies
                .iter()
                .filter(|d| members.contains(&d.name))
            {
                let dev = d.kind == cargo_metadata::DependencyKind::Development;
                *deps.entry(d.name.clone()).or_insert(true) &= dev;
            }
            let deps = deps
                .into_iter()
                .map(|(name, dev_only)| Dependency { name, dev_only })
                .collect();
            (package.name.to_string(), deps)
        })
        .collect();
    for expected in ["hive", "hive-api", "sandbox-game", "sandbox"] {
        assert!(
            crates.iter().any(|(name, _)| name == expected),
            "the workspace lists `{expected}`: is cargo metadata reading the right manifest?"
        );
    }

    let violations = check(LAYERS, &crates);
    assert!(
        violations.is_empty(),
        "the workspace breaks the layer rule of ARCHITECTURE.md:\n{}",
        report(&violations)
    );
}

#[test]
fn table_matches_the_crate_map_of_architecture_md() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/ARCHITECTURE.md");
    let markdown = std::fs::read_to_string(&path).expect("docs/ARCHITECTURE.md is readable");
    let map = read_crate_map(&markdown);
    assert!(
        map.len() >= LAYERS.len(),
        "found {} rows in the crate map but the table has {}: did the map's format change?",
        map.len(),
        LAYERS.len()
    );
    let violations = check_against_map(LAYERS, &map);
    assert!(
        violations.is_empty(),
        "the LAYERS table and the crate map of ARCHITECTURE.md disagree:\n{}",
        report(&violations)
    );
}

// The violating inputs the layering rule must reject. Each test gives `check` one
// bad workspace and expects exactly the violation that names the crates.
#[cfg(test)]
mod violations {
    use super::*;

    /// A crate with these normal dependencies.
    fn krate(name: &str, deps: &[&str]) -> (String, Vec<Dependency>) {
        with_dev(name, deps, &[])
    }

    /// A crate with these normal dependencies and these of its tests only.
    fn with_dev(name: &str, deps: &[&str], dev: &[&str]) -> (String, Vec<Dependency>) {
        let dependency = |dev_only| {
            move |name: &&str| Dependency {
                name: (*name).to_owned(),
                dev_only,
            }
        };
        let normal = deps.iter().map(dependency(false));
        (
            name.to_owned(),
            normal.chain(dev.iter().map(dependency(true))).collect(),
        )
    }

    fn s(text: &str) -> String {
        text.to_owned()
    }

    #[test]
    fn the_planned_workspace_passes() {
        let crates = [
            krate("hive-diagnostics", &[]),
            krate("hive-world", &["hive-diagnostics"]),
            krate("hive-mesh", &["hive-world", "hive-diagnostics"]),
            krate("hive-noise", &[]),
            krate("hive-worldgen", &["hive-noise", "hive-world"]),
            krate("hive-render", &["hive-diagnostics", "hive-assets"]),
            krate("hive-platform", &["hive-jobs"]),
            krate(
                "hive",
                &["hive-render", "hive-platform", "hive-mesh", "hive-api"],
            ),
            krate("hive-api", &[]),
            with_dev("sandbox-game", &["hive-api"], &["hive"]),
            krate("sandbox", &["hive", "hive-api", "sandbox-game"]),
        ];
        assert_eq!(check(LAYERS, &crates), []);
    }

    #[test]
    fn same_layer_dependency_fails() {
        let crates = [krate("hive-mesh", &["hive-physics"])];
        let found = check(LAYERS, &crates);
        assert_eq!(
            found,
            [Violation::SameLayer {
                krate: s("hive-mesh"),
                dep: s("hive-physics"),
            }]
        );
        let message = found[0].to_string();
        assert!(message.contains("hive-mesh") && message.contains("hive-physics"));
    }

    #[test]
    fn upward_dependency_fails() {
        let crates = [krate("hive-world", &["hive-mesh"])];
        let found = check(LAYERS, &crates);
        assert_eq!(
            found,
            [Violation::Upward {
                krate: s("hive-world"),
                dep: s("hive-mesh"),
            }]
        );
        let message = found[0].to_string();
        assert!(message.contains("hive-world") && message.contains("hive-mesh"));
    }

    #[test]
    fn game_or_launcher_depending_on_an_engine_crate_fails() {
        for name in ["sandbox-game", "sandbox"] {
            // In its tests too.
            for crates in [
                krate(name, &["hive-api", "hive-render"]),
                with_dev(name, &["hive-api"], &["hive-render"]),
            ] {
                let found = check(LAYERS, &[crates]);
                assert_eq!(
                    found,
                    [Violation::UsesEngineCrate {
                        krate: s(name),
                        dep: s("hive-render"),
                    }]
                );
                let message = found[0].to_string();
                assert!(message.contains(name) && message.contains("hive-render"));
            }
        }
    }

    #[test]
    fn a_game_may_use_the_libraries_for_games_and_no_other_crate() {
        for crates in [
            krate("sandbox-game", &["hive-api", "hive-noise"]),
            with_dev("sandbox-game", &["hive-api"], &["hive-noise"]),
        ] {
            assert_eq!(check(LAYERS, &[crates]), []);
        }
        // One it may use allows no other, of the library's layer or above it.
        for dep in ["hive-diagnostics", "hive-world", "hive-worldgen"] {
            let crates = krate("sandbox-game", &["hive-api", "hive-noise", dep]);
            assert_eq!(
                check(LAYERS, &[crates]),
                [Violation::UsesEngineCrate {
                    krate: s("sandbox-game"),
                    dep: s(dep),
                }]
            );
        }
    }

    #[test]
    fn launcher_depending_on_a_library_for_games_fails() {
        let found = check(LAYERS, &[krate("sandbox", &["hive", "hive-noise"])]);
        assert_eq!(
            found,
            [Violation::UsesEngineCrate {
                krate: s("sandbox"),
                dep: s("hive-noise"),
            }]
        );
        assert!(found[0].to_string().contains("hive-noise"));
    }

    #[test]
    fn game_depending_on_hive_outside_its_tests_fails() {
        let found = check(LAYERS, &[krate("sandbox-game", &["hive", "hive-api"])]);
        assert_eq!(
            found,
            [Violation::GameUsesHiveOutsideTests {
                krate: s("sandbox-game"),
            }]
        );
        assert!(found[0].to_string().contains("sandbox-game"));
        let tests_only = with_dev("sandbox-game", &["hive-api"], &["hive"]);
        assert_eq!(check(LAYERS, &[tests_only]), []);
    }

    #[test]
    fn game_depending_on_a_launcher_fails() {
        let found = check(LAYERS, &[krate("sandbox-game", &["sandbox"])]);
        assert_eq!(
            found,
            [Violation::Upward {
                krate: s("sandbox-game"),
                dep: s("sandbox"),
            }]
        );
    }

    #[test]
    fn game_depending_on_another_game_fails() {
        let table = [("one", GAMES), ("two", GAMES)];
        let found = check(&table, &[krate("one", &["two"])]);
        assert_eq!(
            found,
            [Violation::SameLayer {
                krate: s("one"),
                dep: s("two"),
            }]
        );
    }

    #[test]
    fn hive_api_depending_on_a_hive_crate_fails() {
        let crates = [krate("hive-api", &["hive-diagnostics"])];
        let found = check(LAYERS, &crates);
        assert_eq!(
            found,
            [Violation::ApiDependsOnHive {
                dep: s("hive-diagnostics"),
            }]
        );
        assert!(found[0].to_string().contains("hive-diagnostics"));
    }

    #[test]
    fn hive_games_and_launchers_may_depend_on_hive_api() {
        let crates = [
            krate("hive", &["hive-api"]),
            krate("sandbox-game", &["hive-api"]),
            krate("sandbox", &["hive-api"]),
        ];
        assert_eq!(check(LAYERS, &crates), []);
    }

    #[test]
    fn engine_crate_depending_on_hive_api_fails() {
        let crates = [krate("hive-render", &["hive-api"])];
        let found = check(LAYERS, &crates);
        assert_eq!(
            found,
            [Violation::ApiUsedByEngineCrate {
                krate: s("hive-render"),
            }]
        );
        assert!(found[0].to_string().contains("hive-render"));
    }

    #[test]
    fn crate_missing_from_the_table_fails() {
        let crates = [krate("hive-newcomer", &[])];
        let found = check(LAYERS, &crates);
        assert_eq!(
            found,
            [Violation::MissingFromTable {
                krate: s("hive-newcomer"),
            }]
        );
        assert!(found[0].to_string().contains("hive-newcomer"));
    }

    #[test]
    fn dependency_missing_from_the_table_fails_once() {
        let crates = [
            krate("hive", &["hive-newcomer"]),
            krate("sandbox", &["hive-newcomer"]),
        ];
        let found = check(LAYERS, &crates);
        assert_eq!(
            found,
            [Violation::MissingFromTable {
                krate: s("hive-newcomer"),
            }]
        );
    }

    #[test]
    fn crate_map_parser_reads_layers_and_package_names() {
        let markdown = "\
| Layer | Crate | Owns | Status |
|---|---|---|---|
| 0 Foundation | `hive-diagnostics` | timers | planned |
| 5 Games | `examples/sandbox` | test game | planned |
| Boundary | `hive-api` | the Game API | planned |
Not a row | at all
";
        assert_eq!(
            read_crate_map(markdown),
            [
                (s("hive-diagnostics"), Layer::Level(0)),
                (s("sandbox"), Layer::Level(5)),
                (s("hive-api"), Layer::Boundary),
            ]
        );
    }

    fn table_rows() -> Vec<(String, Layer)> {
        LAYERS.iter().map(|&(n, l)| (n.to_owned(), l)).collect()
    }

    #[test]
    fn a_map_equal_to_the_table_passes() {
        assert_eq!(check_against_map(LAYERS, &table_rows()), []);
    }

    #[test]
    fn crate_in_the_map_but_not_in_the_table_fails() {
        let mut map = table_rows();
        map.push((s("hive-extra"), Layer::Level(2)));
        assert_eq!(
            check_against_map(LAYERS, &map),
            [Violation::MapCrateNotInTable {
                krate: s("hive-extra"),
            }]
        );
    }

    #[test]
    fn crate_in_the_table_but_not_in_the_map_fails() {
        let mut map = table_rows();
        map.retain(|(name, _)| name != "hive-mesh");
        assert_eq!(
            check_against_map(LAYERS, &map),
            [Violation::TableCrateNotInMap {
                krate: s("hive-mesh"),
            }]
        );
    }

    #[test]
    fn a_layer_that_differs_between_map_and_table_fails() {
        let mut map = table_rows();
        for row in &mut map {
            if row.0 == "hive-mesh" {
                row.1 = Layer::Level(3);
            }
        }
        let found = check_against_map(LAYERS, &map);
        assert_eq!(
            found,
            [Violation::LayerMismatch {
                krate: s("hive-mesh"),
                table: Layer::Level(2),
                map: Layer::Level(3),
            }]
        );
        assert!(found[0].to_string().contains("hive-mesh"));
    }
}
