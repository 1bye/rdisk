//! Pure catalog matching. The caller supplies paths, sibling names, and age evidence.

use rdisk_model::{Category, CleanAction, Tier, Tool};
use std::path::{Path, PathBuf};

/// Concise catalog scope used beside each category heading.
pub fn category_description(category: Category) -> &'static str {
    match category {
        Category::Developer => "Build output, toolchains & worktrees",
        Category::PackageCaches => "Downloaded dependencies",
        Category::AgentSessions => "AI history, snapshots & models",
        Category::AppCaches => "Recreated application data",
        Category::Logs => "Logs & crash reports",
        Category::Installers => "Downloads & device backups",
        Category::TemporaryFiles => "Old temporary files & Trash",
    }
}

/// Policy metadata for detectors that require live tool evidence.
#[derive(Clone, Copy, Debug)]
pub struct ManagedRule {
    /// Stable detector identity.
    pub id: &'static str,
    /// Recovery effort.
    pub tier: Tier,
    /// Recovery instructions and irreversible-operation warning.
    pub regenerate: &'static str,
    /// Primary documentation for the detector.
    pub source: &'static str,
}

/// Tool-owned resources are never inferred from path names alone.
pub const MANAGED: [ManagedRule; 4] = [
    ManagedRule {
        id: "worktree",
        tier: Tier::Rebuild,
        regenerate: "Recreate with git worktree add. Removing a clean worktree cannot be undone.",
        source: "https://git-scm.com/docs/git-worktree",
    },
    ManagedRule {
        id: "rustup-unused",
        tier: Tier::Rebuild,
        regenerate: "Reinstall this named toolchain with rustup toolchain install. Cannot undo.",
        source: "https://rust-lang.github.io/rustup/overrides.html",
    },
    ManagedRule {
        id: "simulator-unavailable",
        tier: Tier::Rebuild,
        regenerate: "Install the runtime and create a new simulator. Existing device state cannot be recovered.",
        source: "https://developer.apple.com/documentation/xcode/running-your-app-in-simulator-or-on-a-device",
    },
    ManagedRule {
        id: "docker-cache",
        tier: Tier::Safe,
        regenerate: "Docker prunes unused build cache and dangling images. Containers and volumes are preserved. Cannot undo.",
        source: "https://docs.docker.com/reference/cli/docker/builder/prune/",
    },
];

/// Clean worktrees are candidates only when their branch is merged or deleted.
pub fn worktree_eligible(clean: bool, merged: bool, branch_deleted: bool) -> bool {
    clean && (merged || branch_deleted)
}

/// Data needed to recognize a cleanable object without filesystem access.
#[derive(Clone, Copy, Debug)]
pub enum Detector {
    /// A generated directory beside one of these project marker files.
    Project {
        /// Parent marker names; a leading `*` matches a suffix.
        markers: &'static [&'static str],
        /// Generated directory names.
        outputs: &'static [&'static str],
    },
    /// An exact path relative to the user's home.
    Exact(&'static str),
    /// Immediate children of a known directory.
    Children {
        /// Home-relative containing directory.
        parent: &'static str,
        /// Optional file suffix filter.
        suffixes: &'static [&'static str],
    },
}

/// Which source of age evidence is authoritative for a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staleness {
    /// Project commit/source time; build-output timestamps never count.
    Project,
    /// All files in the matched subtree must be untouched for this many days.
    Untouched(u32),
    /// No age restriction.
    None,
}

/// Catalog metadata for a specific, recoverable cleaning operation.
#[derive(Clone, Debug)]
pub struct Rule {
    /// Stable identifier for persisted items.
    pub id: &'static str,
    /// Exclusive ownership category.
    pub category: Category,
    /// Recovery effort.
    pub tier: Tier,
    /// Pure matching specification.
    pub detector: Detector,
    /// Required evidence of inactivity.
    pub staleness: Staleness,
    /// User-facing recovery instructions.
    pub regenerate: &'static str,
    /// Permitted operation; never caller-provided executable text.
    pub action: CleanAction,
    /// Primary source documenting this location or tool operation.
    pub source: &'static str,
}

macro_rules! project {
    ($id:literal, [$($marker:literal),+], [$($output:literal),+], $hint:literal, $source:literal) => {
        Rule { id:$id, category:Category::Developer, tier:Tier::Rebuild,
            detector:Detector::Project{markers:&[$($marker),+],outputs:&[$($output),+]},
            staleness:Staleness::Project, regenerate:$hint, action:CleanAction::Trash, source:$source }
    };
}

macro_rules! exact {
    ($id:literal, $path:literal, $cat:ident, $tier:ident, $hint:literal, $source:literal) => {
        Rule {
            id: $id,
            category: Category::$cat,
            tier: Tier::$tier,
            detector: Detector::Exact($path),
            staleness: Staleness::None,
            regenerate: $hint,
            action: CleanAction::Trash,
            source: $source,
        }
    };
}

macro_rules! children {
    ($id:literal, $parent:literal, [$($suffix:literal),*], $cat:ident, $tier:ident, $age:expr, $hint:literal, $source:literal) => {
        Rule {id:$id,category:Category::$cat,tier:Tier::$tier,detector:Detector::Children{parent:$parent,suffixes:&[$($suffix),*]},staleness:$age,regenerate:$hint,action:CleanAction::Trash,source:$source}
    };
}

/// Ordered catalog: specialized paths take precedence over generic cache owners.
pub fn catalog() -> Vec<Rule> {
    let mut rules = vec![
        project!(
            "javascript",
            ["package.json"],
            [
                "node_modules",
                ".next",
                ".nuxt",
                ".turbo",
                ".svelte-kit",
                ".parcel-cache",
                "dist"
            ],
            "Run your package manager install and project build.",
            "https://docs.npmjs.com/cli/v11/configuring-npm/folders"
        ),
        project!(
            "rust",
            ["Cargo.toml"],
            ["target"],
            "Run cargo build; downloaded dependencies remain available.",
            "https://doc.rust-lang.org/cargo/reference/build-cache.html"
        ),
        project!(
            "python",
            ["pyproject.toml", "requirements.txt", "setup.py"],
            [
                ".venv",
                "__pycache__",
                ".pytest_cache",
                ".mypy_cache",
                ".ruff_cache",
                ".tox"
            ],
            "Recreate the environment and run your Python installer/tests.",
            "https://docs.python.org/3/library/venv.html"
        ),
        project!(
            "swift",
            ["Package.swift", "*.xcodeproj"],
            [".build", "build", "Pods"],
            "Build in Xcode or run swift build / pod install.",
            "https://www.swift.org/documentation/package-manager/"
        ),
        project!(
            "jvm",
            ["build.gradle", "build.gradle.kts", "pom.xml"],
            ["build", ".gradle", "target"],
            "Run Gradle or Maven to rebuild dependencies and output.",
            "https://docs.gradle.org/current/userguide/directory_layout.html"
        ),
        project!(
            "zig",
            ["build.zig"],
            [".zig-cache", "zig-cache", "zig-out"],
            "Run zig build.",
            "https://ziglang.org/learn/build-system/"
        ),
        project!(
            "elixir",
            ["mix.exs"],
            ["_build", "deps"],
            "Run mix deps.get and mix compile.",
            "https://hexdocs.pm/mix/Mix.html"
        ),
        project!(
            "dart",
            ["pubspec.yaml"],
            [".dart_tool", "build"],
            "Run dart pub get or flutter build.",
            "https://dart.dev/tools/pub/private-files"
        ),
        project!(
            "terraform",
            ["*.tf"],
            [".terraform"],
            "Run terraform init. State files are never matched.",
            "https://developer.hashicorp.com/terraform/cli/init"
        ),
        exact!(
            "npm",
            ".npm/_cacache",
            PackageCaches,
            Safe,
            "npm downloads missing packages on demand.",
            "https://docs.npmjs.com/cli/v11/commands/npm-cache/"
        ),
        exact!(
            "cargo-registry",
            ".cargo/registry",
            PackageCaches,
            Safe,
            "Cargo downloads registry dependencies on demand.",
            "https://doc.rust-lang.org/cargo/guide/cargo-home.html"
        ),
        exact!(
            "cargo-git",
            ".cargo/git",
            PackageCaches,
            Safe,
            "Cargo fetches Git dependencies on demand.",
            "https://doc.rust-lang.org/cargo/guide/cargo-home.html"
        ),
        exact!(
            "bun",
            ".bun/install/cache",
            PackageCaches,
            Safe,
            "Run bun install to download packages again.",
            "https://bun.sh/docs/pm/global-cache"
        ),
        exact!(
            "yarn-mac",
            "Library/Caches/Yarn",
            PackageCaches,
            Safe,
            "Run yarn install.",
            "https://classic.yarnpkg.com/lang/en/docs/cli/cache/"
        ),
        exact!(
            "yarn-linux",
            ".cache/yarn",
            PackageCaches,
            Safe,
            "Run yarn install.",
            "https://classic.yarnpkg.com/lang/en/docs/cli/cache/"
        ),
        exact!(
            "pip-mac",
            "Library/Caches/pip",
            PackageCaches,
            Safe,
            "pip downloads missing wheels again.",
            "https://pip.pypa.io/en/stable/topics/caching/"
        ),
        exact!(
            "pip-linux",
            ".cache/pip",
            PackageCaches,
            Safe,
            "pip downloads missing wheels again.",
            "https://pip.pypa.io/en/stable/topics/caching/"
        ),
        exact!(
            "uv-mac",
            "Library/Caches/uv",
            PackageCaches,
            Safe,
            "uv downloads packages again. Cleaner cannot be undone.",
            "https://docs.astral.sh/uv/concepts/cache/"
        ),
        exact!(
            "uv-linux",
            ".cache/uv",
            PackageCaches,
            Safe,
            "uv downloads packages again. Cleaner cannot be undone.",
            "https://docs.astral.sh/uv/concepts/cache/"
        ),
        exact!(
            "pnpm-mac",
            "Library/pnpm/store",
            PackageCaches,
            Safe,
            "pnpm store prune removes only unreferenced entries; cannot undo.",
            "https://pnpm.io/cli/store"
        ),
        exact!(
            "pnpm-linux",
            ".local/share/pnpm/store",
            PackageCaches,
            Safe,
            "pnpm downloads missing packages again; cannot undo prune.",
            "https://pnpm.io/cli/store"
        ),
        exact!(
            "poetry-mac",
            "Library/Caches/pypoetry/cache",
            PackageCaches,
            Safe,
            "Poetry downloads cached packages again; environments are preserved.",
            "https://python-poetry.org/docs/configuration/#cache-dir"
        ),
        exact!(
            "poetry-linux",
            ".cache/pypoetry/cache",
            PackageCaches,
            Safe,
            "Poetry downloads cached packages again; environments are preserved.",
            "https://python-poetry.org/docs/configuration/#cache-dir"
        ),
        exact!(
            "go-build-mac",
            "Library/Caches/go-build",
            PackageCaches,
            Safe,
            "Go rebuilds cached compilation output.",
            "https://pkg.go.dev/cmd/go#hdr-Build_and_test_caching"
        ),
        exact!(
            "go-build-linux",
            ".cache/go-build",
            PackageCaches,
            Safe,
            "Go rebuilds cached compilation output.",
            "https://pkg.go.dev/cmd/go#hdr-Build_and_test_caching"
        ),
        exact!(
            "go-modules",
            "go/pkg/mod",
            PackageCaches,
            Safe,
            "Go downloads modules on the next build.",
            "https://go.dev/ref/mod#module-cache"
        ),
        exact!(
            "gradle",
            ".gradle/caches",
            PackageCaches,
            Safe,
            "Gradle downloads dependencies and rebuilds its cache.",
            "https://docs.gradle.org/current/userguide/directory_layout.html"
        ),
        exact!(
            "maven",
            ".m2/repository",
            PackageCaches,
            Safe,
            "Maven downloads dependencies again; preserve locally published artifacts yourself.",
            "https://maven.apache.org/guides/introduction/introduction-to-repositories.html"
        ),
        exact!(
            "homebrew",
            "Library/Caches/Homebrew",
            PackageCaches,
            Safe,
            "brew cleanup removes stale downloads; cannot undo.",
            "https://docs.brew.sh/Manpage#cleanup-options-formulacask-"
        ),
        exact!(
            "cocoapods",
            "Library/Caches/CocoaPods",
            PackageCaches,
            Safe,
            "Run pod install.",
            "https://guides.cocoapods.org/terminal/commands.html#cache"
        ),
        exact!(
            "playwright-mac",
            "Library/Caches/ms-playwright",
            PackageCaches,
            Safe,
            "Run playwright install.",
            "https://playwright.dev/docs/browsers#managing-browser-binaries"
        ),
        exact!(
            "playwright-linux",
            ".cache/ms-playwright",
            PackageCaches,
            Safe,
            "Run playwright install.",
            "https://playwright.dev/docs/browsers#managing-browser-binaries"
        ),
        exact!(
            "puppeteer",
            ".cache/puppeteer",
            PackageCaches,
            Safe,
            "Run puppeteer browsers install.",
            "https://pptr.dev/guides/configuration"
        ),
        children!(
            "derived-data",
            "Library/Developer/Xcode/DerivedData",
            [],
            Developer,
            Rebuild,
            Staleness::None,
            "Build the project in Xcode again.",
            "https://developer.apple.com/documentation/xcode"
        ),
        children!(
            "archives",
            "Library/Developer/Xcode/Archives",
            [],
            Developer,
            Review,
            Staleness::None,
            "Archives contain distribution builds and dSYMs. Keep those you need.",
            "https://developer.apple.com/documentation/xcode/distributing-your-app-for-beta-testing-and-releases"
        ),
        children!(
            "device-support",
            "Library/Developer/Xcode/iOS DeviceSupport",
            [],
            Developer,
            Rebuild,
            Staleness::None,
            "Reconnect the device to download support files again.",
            "https://developer.apple.com/documentation/xcode"
        ),
        exact!(
            "claude-debug",
            ".claude/debug",
            AgentSessions,
            Safe,
            "Diagnostics are written again when Claude Code runs.",
            "https://code.claude.com/docs/en/monitoring-usage"
        ),
        exact!(
            "claude-shell",
            ".claude/shell-snapshots",
            AgentSessions,
            Safe,
            "Shell snapshots are recreated by Claude Code.",
            "https://github.com/anthropics/claude-code"
        ),
        exact!(
            "codex-logs",
            ".codex/log",
            AgentSessions,
            Safe,
            "Codex writes diagnostics again.",
            "https://github.com/openai/codex"
        ),
        exact!(
            "codex-shell",
            ".codex/shell_snapshots",
            AgentSessions,
            Safe,
            "Codex recreates shell snapshots.",
            "https://github.com/openai/codex"
        ),
        exact!(
            "ollama",
            ".ollama/models",
            AgentSessions,
            Review,
            "Download models again with ollama pull; local custom models may be lost.",
            "https://docs.ollama.com/faq#where-are-models-stored"
        ),
        exact!(
            "huggingface",
            ".cache/huggingface",
            AgentSessions,
            Review,
            "Models download again; review local artifacts before removing.",
            "https://huggingface.co/docs/huggingface_hub/guides/manage-cache"
        ),
        exact!(
            "lmstudio",
            ".lmstudio/models",
            AgentSessions,
            Review,
            "Download models in LM Studio again.",
            "https://lmstudio.ai/docs/app/basics/download-model"
        ),
        children!(
            "app-cache-mac",
            "Library/Caches",
            [],
            AppCaches,
            Safe,
            Staleness::None,
            "The application recreates this cache.",
            "https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/FileSystemOverview/FileSystemOverview.html"
        ),
        children!(
            "app-logs",
            "Library/Logs",
            [],
            Logs,
            Safe,
            Staleness::None,
            "Logs are recreated; older diagnostics cannot be recovered after emptying Trash.",
            "https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/FileSystemOverview/FileSystemOverview.html"
        ),
        children!(
            "crashes",
            "Library/Logs/DiagnosticReports",
            [],
            Logs,
            Safe,
            Staleness::None,
            "New crash reports are generated when applications crash.",
            "https://developer.apple.com/documentation/xcode/diagnosing-issues-using-crash-reports-and-device-logs"
        ),
        children!(
            "installers",
            "Downloads",
            [".dmg", ".pkg"],
            Installers,
            Review,
            Staleness::None,
            "Download the installer again; verify it is still available.",
            "https://support.apple.com/guide/mac-help/install-and-uninstall-other-apps-mh35835/mac"
        ),
        children!(
            "old-downloads",
            "Downloads",
            [],
            Installers,
            Review,
            Staleness::Untouched(30),
            "Downloads may be unique. Restore from Trash before emptying it.",
            "https://support.apple.com/guide/mac-help/optimize-storage-space-sysp4ee93ca4/mac"
        ),
        children!(
            "ios-backups",
            "Library/Application Support/MobileSync/Backup",
            [],
            Installers,
            Review,
            Staleness::None,
            "This is device history. Make a new backup before removal.",
            "https://support.apple.com/en-us/108809"
        ),
        children!(
            "trash",
            ".Trash",
            [],
            TemporaryFiles,
            Safe,
            Staleness::None,
            "Undo restores the previous Trash location; no permanent emptying.",
            "https://support.apple.com/guide/mac-help/delete-files-and-folders-on-mac-mchlp1093/mac"
        ),
    ];

    for (id, parent) in [
        ("conda", ".conda/pkgs"),
        ("miniconda", "miniconda3/pkgs"),
        ("anaconda", "anaconda3/pkgs"),
        ("miniforge", "miniforge3/pkgs"),
        ("mambaforge", "mambaforge/pkgs"),
    ] {
        rules.push(Rule {id,category:Category::PackageCaches,tier:Tier::Safe,detector:Detector::Children {parent,suffixes:&[".conda",".tar.bz2"]},staleness:Staleness::None,regenerate:"Conda downloads package archives again. Extracted packages and environments are preserved.",action:CleanAction::Trash,source:"https://docs.conda.io/projects/conda/en/latest/commands/clean.html"});
    }

    rules.push(children!(
        "app-cache-linux",
        ".cache",
        [],
        AppCaches,
        Safe,
        Staleness::None,
        "The application recreates its cache.",
        "https://specifications.freedesktop.org/basedir-spec/latest/"
    ));
    rules.push(children!(
        "trash-linux",
        ".local/share/Trash/files",
        [],
        TemporaryFiles,
        Safe,
        Staleness::None,
        "Undo restores the previous Trash location. No permanent emptying.",
        "https://specifications.freedesktop.org/trash-spec/latest/"
    ));
    rules.push(exact!(
        "claude-cache",
        ".claude/cache",
        AgentSessions,
        Safe,
        "Claude Code recreates cached data.",
        "https://github.com/anthropics/claude-code"
    ));
    rules.push(exact!(
        "codex-cache",
        ".codex/cache",
        AgentSessions,
        Safe,
        "Codex recreates cached data.",
        "https://github.com/openai/codex"
    ));
    for (id, path, tier, category) in [
        (
            "vscode-linux-cache",
            ".config/Code/Cache",
            Tier::Safe,
            Category::AppCaches,
        ),
        (
            "vscode-linux-cached-data",
            ".config/Code/CachedData",
            Tier::Safe,
            Category::AppCaches,
        ),
        (
            "cursor-linux-cache",
            ".config/Cursor/Cache",
            Tier::Safe,
            Category::AppCaches,
        ),
        (
            "cursor-linux-cached-data",
            ".config/Cursor/CachedData",
            Tier::Safe,
            Category::AppCaches,
        ),
        (
            "windsurf-linux-cache",
            ".config/Windsurf/Cache",
            Tier::Safe,
            Category::AppCaches,
        ),
        (
            "windsurf-linux-cached-data",
            ".config/Windsurf/CachedData",
            Tier::Safe,
            Category::AppCaches,
        ),
        (
            "vscode-linux-history",
            ".config/Code/User/workspaceStorage",
            Tier::Review,
            Category::AgentSessions,
        ),
        (
            "cursor-linux-history",
            ".config/Cursor/User/workspaceStorage",
            Tier::Review,
            Category::AgentSessions,
        ),
        (
            "windsurf-linux-history",
            ".config/Windsurf/User/workspaceStorage",
            Tier::Review,
            Category::AgentSessions,
        ),
    ] {
        rules.push(Rule {
            id,
            category,
            tier,
            detector: Detector::Exact(path),
            staleness: Staleness::None,
            regenerate: if tier == Tier::Review {
                "Workspace history may be irreplaceable. Restore it from Trash before emptying."
            } else {
                "The editor recreates cached data."
            },
            action: CleanAction::Trash,
            source: "https://code.visualstudio.com/docs/setup/uninstall",
        });
    }

    // Containers with active environments must never be matched as whole caches.
    for rule in &mut rules {
        rule.action = match rule.id {
            "uv-mac" | "uv-linux" => CleanAction::Tool(Tool::Uv),
            "pnpm-mac" | "pnpm-linux" => CleanAction::Tool(Tool::Pnpm),

            _ => rule.action.clone(),
        };
    }

    for editor in ["Code", "Cursor", "Windsurf", "Zed"] {
        let (cache_id, history_id, root) = match editor {
            "Code" => (
                "vscode-cache",
                "vscode-history",
                "Library/Application Support/Code",
            ),
            "Cursor" => (
                "cursor-cache",
                "cursor-history",
                "Library/Application Support/Cursor",
            ),
            "Windsurf" => (
                "windsurf-cache",
                "windsurf-history",
                "Library/Application Support/Windsurf",
            ),
            _ => (
                "zed-cache",
                "zed-history",
                "Library/Application Support/Zed",
            ),
        };
        // Static strings keep the catalog data inspectable without leaking allocations.
        let paths: &[&'static str] = match editor {
            "Code" => &[
                "Library/Application Support/Code/Cache",
                "Library/Application Support/Code/CachedData",
            ],
            "Cursor" => &[
                "Library/Application Support/Cursor/Cache",
                "Library/Application Support/Cursor/CachedData",
            ],
            "Windsurf" => &[
                "Library/Application Support/Windsurf/Cache",
                "Library/Application Support/Windsurf/CachedData",
            ],
            _ => &["Library/Caches/dev.zed.Zed"],
        };
        for path in paths {
            rules.push(Rule {
                id: cache_id,
                category: Category::AppCaches,
                tier: Tier::Safe,
                detector: Detector::Exact(path),
                staleness: Staleness::None,
                regenerate: "The editor recreates cached data.",
                action: CleanAction::Trash,
                source: "https://code.visualstudio.com/docs/setup/uninstall",
            });
        }
        let path = match root {
            "Library/Application Support/Code" => {
                "Library/Application Support/Code/User/workspaceStorage"
            }
            "Library/Application Support/Cursor" => {
                "Library/Application Support/Cursor/User/workspaceStorage"
            }
            "Library/Application Support/Windsurf" => {
                "Library/Application Support/Windsurf/User/workspaceStorage"
            }
            _ => "Library/Application Support/Zed/workspaceStorage",
        };
        rules.push(Rule {
            id: history_id,
            category: Category::AgentSessions,
            tier: Tier::Review,
            detector: Detector::Exact(path),
            staleness: Staleness::None,
            regenerate: "Workspace history and unsaved editor state may be irreplaceable.",
            action: CleanAction::Trash,
            source: "https://code.visualstudio.com/docs/setup/uninstall",
        });
    }

    rules
}

impl Rule {
    /// Tests one candidate using only caller-supplied filesystem facts.
    pub fn matches(&self, relative: &Path, siblings: &[String], is_dir: bool) -> bool {
        match self.detector {
            Detector::Exact(path) => is_dir && relative == Path::new(path),
            Detector::Children { parent, suffixes } => {
                relative.parent() == Some(Path::new(parent))
                    && (suffixes.is_empty()
                        || relative
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| suffixes.iter().any(|s| n.ends_with(s))))
            }
            Detector::Project { markers, outputs } => {
                is_dir
                    && relative
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| outputs.contains(&n))
                    && markers.iter().any(|m| {
                        siblings
                            .iter()
                            .any(|n| m.strip_prefix('*').map_or(n == m, |s| n.ends_with(s)))
                    })
            }
        }
    }

    /// Known-path roots for the scanner's quick phase, relative to home.
    pub fn probe(&self) -> Option<PathBuf> {
        match self.detector {
            Detector::Exact(path) => Some(path.into()),
            Detector::Children { parent, .. } => Some(parent.into()),
            Detector::Project { .. } => None,
        }
    }
}

/// Matches a session transcript without treating history as disposable cache.
pub fn transcript(relative: &Path) -> Option<&'static str> {
    let jsonl = relative.extension().is_some_and(|s| s == "jsonl");
    if jsonl && relative.starts_with(".claude/projects") {
        Some("claude-transcript")
    } else if jsonl
        && (relative.starts_with(".codex/sessions")
            || relative.starts_with(".codex/archived_sessions"))
    {
        Some("codex-transcript")
    } else {
        None
    }
}
