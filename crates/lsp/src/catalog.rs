//! The language servers Sennit can install. The list is part of the app: showing it asks nobody
//! anything. Versions are fixed, and so are the hashes of files downloaded directly.
use std::path::{Path, PathBuf};

/// One file of a release, for one kind of computer.
#[derive(Debug)]
pub struct File {
    /// As in `std::env::consts::OS`.
    pub os: &'static str,
    /// As in `std::env::consts::ARCH`.
    pub arch: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    /// The program inside the archive, or what to call the file if it is the program itself.
    pub program: &'static str,
}

/// Where a server comes from.
#[derive(Debug)]
pub enum Source {
    /// One file, checked against its hash.
    Download(&'static [File]),
    /// Packages with exact versions, installed by the user's npm.
    Npm(&'static [&'static str]),
    /// A Go program with its exact version, built by the user's Go.
    Go(&'static str),
    /// Sennit cannot install it; the text says how to.
    Manual(&'static str),
}

#[derive(Debug)]
pub struct Entry {
    /// Also the name of its folder.
    pub id: &'static str,
    pub name: &'static str,
    /// What it is for, as shown.
    pub languages: &'static str,
    pub about: &'static str,
    pub version: &'static str,
    pub license: &'static str,
    pub website: &'static str,
    /// The programs it brings, by the names in [`crate::servers::candidates`].
    pub programs: &'static [&'static str],
    pub source: Source,
}

const fn file(
    os: &'static str,
    arch: &'static str,
    url: &'static str,
    sha256: &'static str,
    size: u64,
    program: &'static str,
) -> File {
    File {
        os,
        arch,
        url,
        sha256,
        size,
        program,
    }
}

const X64: &str = "x86_64";
const ARM: &str = "aarch64";

pub static CATALOG: &[Entry] = &[
    Entry {
        id: "rust-analyzer",
        name: "rust-analyzer",
        languages: "Rust",
        about: "The Rust project's own server. Needs Rust itself, and may have rustup add the source of the standard library.",
        version: "2026-12-28",
        license: "MIT or Apache-2.0",
        website: "https://rust-analyzer.github.io",
        programs: &["rust-analyzer"],
        source: Source::Download(&[
            file("linux", X64, "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-unknown-linux-gnu.gz", "2611c78a21cddfc3f7e8755783b1d984b81f4cf23f5cfec70a4f3a0378429578", 15_817_564, "rust-analyzer"),
            file("linux", ARM, "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-aarch64-unknown-linux-gnu.gz", "8c44f363581353a47fe8d8f200548ee98526015c9e0d9e40480ef83a434c4a77", 15_336_382, "rust-analyzer"),
            file("macos", X64, "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-apple-darwin.gz", "5111c8b7c93dffe7e0f6243c8b20ce2991bca8eefd3f2991750be56729fb0444", 15_098_688, "rust-analyzer"),
            file("macos", ARM, "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-aarch64-apple-darwin.gz", "556215a084e400e6deb987b8709af36ccc06813c48188e417806e617a211eb44", 14_504_901, "rust-analyzer"),
            file("windows", X64, "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-pc-windows-msvc.zip", "905b2203b3160fa88dcac0e10e69d9eb08b5827596bdd15d907f8740769c2849", 18_169_300, "rust-analyzer.exe"),
            file("windows", ARM, "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-aarch64-pc-windows-msvc.zip", "0fc00ed1e48e3f566133541b0b4a2f98091d7a1b0f16668e2e575683f4e86d03", 16_473_566, "rust-analyzer.exe"),
        ]),
    },
    Entry {
        id: "typescript",
        name: "TypeScript",
        languages: "TypeScript, JavaScript, TSX, JSX",
        about: "typescript-language-server, with a TypeScript 5.9 of its own for projects that have none or have version 7, which it cannot use.",
        version: "6.1.0",
        license: "Apache-2.0",
        website: "https://github.com/typescript-language-server/typescript-language-server",
        programs: &["typescript-language-server"],
        source: Source::Npm(&["typescript-language-server@6.1.0", "typescript@5.9.3"]),
    },
    Entry {
        id: "pyright",
        name: "Pyright",
        languages: "Python",
        about: "Microsoft's type checker for Python: problems, completion and types.",
        version: "1.1.414",
        license: "MIT",
        website: "https://microsoft.github.io/pyright",
        programs: &["pyright-langserver"],
        source: Source::Npm(&["pyright@1.1.414"]),
    },
    Entry {
        id: "clangd",
        name: "clangd",
        languages: "C, C++",
        about: "The LLVM project's server. Bigger projects need a compile_commands.json so it knows how they are built.",
        version: "23.1.0",
        license: "Apache-2.0 with LLVM exception",
        website: "https://clangd.llvm.org",
        programs: &["clangd"],
        source: Source::Download(&[
            file("linux", X64, "https://github.com/clangd/clangd/releases/download/23.1.0/clangd-linux-23.1.0.zip", "e53b1a96196095faedb7642cf64964f7fb9ad4a0c1f00dd2c172a3d9dcbafdfd", 117_949_007, "clangd_23.1.0/bin/clangd"),
            file("macos", X64, CLANGD_MAC, CLANGD_MAC_HASH, 100_060_151, "clangd_23.1.0/bin/clangd"),
            file("macos", ARM, CLANGD_MAC, CLANGD_MAC_HASH, 100_060_151, "clangd_23.1.0/bin/clangd"),
            file("windows", X64, "https://github.com/clangd/clangd/releases/download/23.1.0/clangd-windows-23.1.0.zip", "23412a240756a162e7b98a282f36aa2a23a88db5ce16a0cbc4fef7253768c810", 29_690_805, "clangd_23.1.0/bin/clangd.exe"),
        ]),
    },
    Entry {
        id: "gopls",
        name: "gopls",
        languages: "Go",
        about: "The Go team's own server.",
        version: "0.25.0",
        license: "BSD-3-Clause",
        website: "https://go.dev/gopls",
        programs: &["gopls"],
        source: Source::Go("golang.org/x/tools/gopls@v0.25.0"),
    },
    Entry {
        id: "web",
        name: "HTML, CSS and JSON",
        languages: "HTML, CSS, SCSS, JSON",
        about: "The three servers from VS Code, as separate programs.",
        version: "4.10.0",
        license: "MIT",
        website: "https://github.com/hrsh7th/vscode-langservers-extracted",
        programs: &[
            "vscode-html-language-server",
            "vscode-css-language-server",
            "vscode-json-language-server",
        ],
        source: Source::Npm(&["vscode-langservers-extracted@4.10.0"]),
    },
    Entry {
        id: "intelephense",
        name: "Intelephense",
        languages: "PHP",
        about: "Free to use, but not open source. A few features need a license from its maker.",
        version: "1.18.5",
        license: "Proprietary",
        website: "https://intelephense.com",
        programs: &["intelephense"],
        source: Source::Npm(&["intelephense@1.18.5"]),
    },
    Entry {
        id: "bash",
        name: "Bash",
        languages: "Bash, shell scripts",
        about: "Completion, definitions and hover. Shows problems if shellcheck is installed.",
        version: "5.8.1",
        license: "MIT",
        website: "https://github.com/bash-lsp/bash-language-server",
        programs: &["bash-language-server"],
        source: Source::Npm(&["bash-language-server@5.8.1"]),
    },
    Entry {
        id: "yaml",
        name: "YAML",
        languages: "YAML",
        about: "Red Hat's server. It fetches the schemas of files it knows from schemastore.org itself.",
        version: "2.0.0",
        license: "MIT",
        website: "https://github.com/redhat-developer/yaml-language-server",
        programs: &["yaml-language-server"],
        source: Source::Npm(&["yaml-language-server@2.0.0"]),
    },
    Entry {
        id: "taplo",
        name: "Taplo",
        languages: "TOML",
        about: "Problems, completion and formatting for TOML files.",
        version: "0.10.0",
        license: "MIT",
        website: "https://taplo.tamasfe.dev",
        programs: &["taplo"],
        source: Source::Download(&[
            file("linux", X64, "https://github.com/tamasfe/taplo/releases/download/0.10.0/taplo-linux-x86_64.gz", "8fe196b894ccf9072f98d4e1013a180306e17d244830b03986ee5e8eabeb6156", 5_116_068, "taplo"),
            file("linux", ARM, "https://github.com/tamasfe/taplo/releases/download/0.10.0/taplo-linux-aarch64.gz", "033681d01eec8376c3fd38fa3703c79316f5e14bb013d859943b60a07bccdcc3", 4_631_779, "taplo"),
            file("macos", X64, "https://github.com/tamasfe/taplo/releases/download/0.10.0/taplo-darwin-x86_64.gz", "898122cde3a0b1cd1cbc2d52d3624f23338218c91b5ddb71518236a4c2c10ef2", 4_921_954, "taplo"),
            file("macos", ARM, "https://github.com/tamasfe/taplo/releases/download/0.10.0/taplo-darwin-aarch64.gz", "713734314c3e71894b9e77513c5349835eefbd52908445a0d73b0c7dc469347d", 4_616_415, "taplo"),
            file("windows", X64, "https://github.com/tamasfe/taplo/releases/download/0.10.0/taplo-windows-x86_64.zip", "1615eed140039bd58e7089109883b1c434de5d6de8f64a993e6e8c80ca57bdf9", 5_182_591, "taplo.exe"),
            file("windows", ARM, "https://github.com/tamasfe/taplo/releases/download/0.10.0/taplo-windows-aarch64.zip", "65a50c5d3b78f6014e6bc6d64eb6dc1d4992bc236589c9bb29e5609fc3454674", 4_810_289, "taplo.exe"),
        ]),
    },
    Entry {
        id: "marksman",
        name: "Marksman",
        languages: "Markdown",
        about: "Completion, definitions and problems for links between notes and headings.",
        version: "2026-12-18",
        license: "MIT",
        website: "https://github.com/artempyanykh/marksman",
        programs: &["marksman"],
        source: Source::Download(&[
            file("linux", X64, "https://github.com/artempyanykh/marksman/releases/download/2026-12-18/marksman-linux-x64", "17fefa47545f798cea8b92fe28a4a1e12c9bde016035c0f040a9cca363ca2f84", 22_889_635, "marksman"),
            file("linux", ARM, "https://github.com/artempyanykh/marksman/releases/download/2026-12-18/marksman-linux-arm64", "63ee15f8e766cdc1dc9546a15755077af7adf02b46777eb3b579e9ad1b79e7d0", 22_221_245, "marksman"),
            file("macos", X64, MARKSMAN_MAC, MARKSMAN_MAC_HASH, 43_852_249, "marksman"),
            file("macos", ARM, MARKSMAN_MAC, MARKSMAN_MAC_HASH, 43_852_249, "marksman"),
            file("windows", X64, "https://github.com/artempyanykh/marksman/releases/download/2026-12-18/marksman.exe", "549108489d30436c98e8a565707d8eea339375ad72b54109209b1d3e19398ae1", 20_844_576, "marksman.exe"),
        ]),
    },
    Entry {
        id: "jdtls",
        name: "Eclipse JDT",
        languages: "Java",
        about: "The server behind most Java editors.",
        version: "",
        license: "EPL-2.0",
        website: "https://github.com/eclipse-jdtls/eclipse.jdt.ls",
        programs: &["jdtls"],
        source: Source::Manual("Install jdtls with your system's package manager (for example brew install jdtls)."),
    },
    Entry {
        id: "csharp-ls",
        name: "csharp-ls",
        languages: "C#",
        about: "A small server built on Roslyn.",
        version: "",
        license: "MIT",
        website: "https://github.com/razzmatazz/csharp-language-server",
        programs: &["csharp-ls"],
        source: Source::Manual("Install it with the .NET SDK: dotnet tool install --global csharp-ls"),
    },
    Entry {
        id: "antt",
        name: "AnTT",
        languages: "AnTT, the proofs of Rattle",
        about: "Part of Rattle's own tools.",
        version: "",
        license: "See Rattle",
        website: "https://github.com/anthropics/rattle",
        programs: &["antt"],
        source: Source::Manual("Build antt from the Rattle repository and put it on your PATH."),
    },
    Entry {
        id: "blood",
        name: "Blood",
        languages: "Blood",
        about: "Part of the Blood compiler, so it always fits the version you build with. Problems, and hover and definitions while the file has no errors; no completion yet.",
        version: "",
        license: "MIT",
        website: "https://github.com/anomalyco/blood",
        programs: &["blood"],
        source: Source::Manual("Install Blood as described on blood-lang.org, put blood on your PATH and restart Sennit."),
    },
];

const CLANGD_MAC: &str =
    "https://github.com/clangd/clangd/releases/download/23.1.0/clangd-mac-23.1.0.zip";
const CLANGD_MAC_HASH: &str = "1082e6638223b785ca2daf0939f13afcd0bb95c84ee9a4bbaff4745365159253";
const MARKSMAN_MAC: &str =
    "https://github.com/artempyanykh/marksman/releases/download/2026-12-18/marksman-macos";
const MARKSMAN_MAC_HASH: &str = "d4ac666180fa1489ac2a9018e0a767cea07805c0ffcb45890477abb4db66b7ab";

/// The entry with this id.
pub fn entry(id: &str) -> Option<&'static Entry> {
    CATALOG.iter().find(|e| e.id == id)
}

/// The entry that brings one of the servers for a language.
pub fn for_language(lang: &str) -> Option<&'static Entry> {
    let known = crate::servers::candidates(lang);
    CATALOG
        .iter()
        .find(|e| known.iter().any(|(name, _)| e.programs.contains(name)))
}

impl Entry {
    /// The file for this computer, for servers that are downloaded directly.
    pub fn file(&self) -> Option<&'static File> {
        let Source::Download(files) = &self.source else {
            return None;
        };
        files
            .iter()
            .find(|f| f.os == std::env::consts::OS && f.arch == std::env::consts::ARCH)
    }

    /// The program that has to be there to install it, and what the user knows it as.
    pub fn needs(&self) -> Option<(&'static str, &'static str)> {
        match self.source {
            Source::Npm(_) => Some(("npm", "Node.js")),
            Source::Go(_) => Some(("go", "Go")),
            _ => None,
        }
    }

    /// Its folder, inside the one for all servers.
    pub fn dir(&self, servers: &Path) -> PathBuf {
        servers.join(self.id)
    }

    /// One of its programs, inside the folder it is (being) installed in.
    pub(crate) fn program_in(&self, dir: &Path, name: &str) -> Option<PathBuf> {
        if !self.programs.contains(&name) {
            return None;
        }
        match self.source {
            Source::Download(_) => Some(dir.join(self.file()?.program)).filter(|p| p.is_file()),
            Source::Npm(_) => agents::find_in(&dir.join("node_modules").join(".bin"), name),
            Source::Go(_) => agents::find_in(&dir.join("bin"), name),
            Source::Manual(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_language_has_an_entry() {
        for lang in [
            "rust",
            "python",
            "javascript",
            "typescript",
            "tsx",
            "go",
            "c",
            "cpp",
            "bash",
            "html",
            "css",
            "json",
            "yaml",
            "toml",
            "markdown",
            "java",
            "csharp",
            "php",
            "antt",
            "blood",
        ] {
            assert!(for_language(lang).is_some(), "{lang}");
        }
        assert!(for_language("text").is_none());
    }

    #[test]
    fn entries_are_exact() {
        for (i, e) in CATALOG.iter().enumerate() {
            assert!(CATALOG[..i].iter().all(|o| o.id != e.id), "{} twice", e.id);
            assert!(e.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            match &e.source {
                Source::Download(files) => {
                    for f in *files {
                        assert!(f.url.starts_with("https://github.com/"), "{}", f.url);
                        assert!(f.url.contains(e.version), "{}", f.url);
                        assert!(f.sha256.len() == 64 && f.size > 0);
                    }
                }
                Source::Npm(packages) => {
                    assert!(packages[0].ends_with(&format!("@{}", e.version)));
                    assert!(packages.iter().all(|p| p.contains('@')));
                }
                Source::Go(module) => assert!(module.ends_with(&format!("@v{}", e.version))),
                Source::Manual(how) => assert!(!how.is_empty()),
            }
        }
    }
}
