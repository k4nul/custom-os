# Module sources

custom-os normalizes built-in names, project-local modules, local path packages,
and Git packages into one resolved source identity before graph generation.

## Built-in and project-local

```console
custom-os module add diagnostics
```

A plain name selects an existing built-in or project module. Built-ins are
locked to the framework revision; project modules are hashed from their source
tree. `module add` does not accept path or Git syntax.

## Local path

```console
custom-os module install ../custom-os-module-greeting
```

The resolver canonicalizes the directory for use on the current host, rejects
symlink components/root and unsafe entries, requires regular
`custom-os-module.toml` and `Cargo.toml` files, validates the package, and hashes
the tree. Only a portable path relative to the project is written to config and
lock; an absolute cache/home path is never part of the identity.

Path packages are deliberately mutable and layout-dependent. By default, a path
inside a Git worktree is rejected when it has modified, untracked, or ignored
files below the package root. A non-Git path can still be used, but cannot carry
Git cleanliness evidence. Release inputs should prefer a clean exact-commit Git
source.

## HTTPS Git

Accepted examples:

```text
git+https://github.com/example/greeting#v0.1.0
git+https://github.com/example/greeting?tag=v0.1.0
git+https://github.com/example/greeting?branch=stable
git+https://github.com/example/greeting?rev=0123456789abcdef0123456789abcdef01234567
git+https://github.com/example/modules?rev=0123456789abcdef0123456789abcdef01234567&subdir=greeting
```

Only HTTPS network URLs are accepted. Credentials, local/file protocols, URL
query/fragment content outside the source grammar, traversal, percent-encoded
paths, unsafe refs, duplicate selectors, and malformed authorities are rejected.
Repository host casing and a trailing `.git`/slash normalize out of the lock
identity.

Tags, branches, and `HEAD` require online resolution. The lock always records a
full lowercase 40-character commit, normalized repository, optional safe
subdirectory, manifest hash, and source content hash. An ordinary locked build
reuses that commit; only `module update [name]` or another explicit lock update
re-resolves a symbolic selector.

## Git cache

Immutable entries are keyed by normalized repository, commit, and subdirectory.
On Linux, `$XDG_CACHE_HOME/custom-os/git` is preferred; without
`XDG_CACHE_HOME`, the fallback is `$HOME/.cache/custom-os/git`. macOS and Windows
use their platform cache bases. Cache locations never enter `custom-os.lock`.

Population uses a per-key lock, a temporary staging directory, full content
rehash, metadata write, and atomic rename. Existing entries are rehashed before
reuse. Offline lookup starts no Git process and requires both a locked content
hash and a valid entry.

Git symlinks, gitlink/submodule entries, Git LFS pointer files, unsupported tree
entries, and selected-tree file/byte-limit violations are rejected. Submodules
and LFS objects are not initialized automatically.

### Size-limit limitation

The default selected package tree limit is 16 MiB and 4,096 files. Git's fetch
`blob:limit` applies per object, not as a total network-transfer quota. custom-os
does enforce aggregate file count and bytes over the selected tree after the
fetch metadata is available, but a repository containing many small blobs or
large objects outside `subdir` can transfer more data than that selected-tree
limit. Treat the limit as a package acceptance bound, not a hard bandwidth or
denial-of-service sandbox.

See [Offline builds](OFFLINE_BUILDS.md), [Lock file](LOCKFILE.md), and
[External-module security](EXTERNAL_MODULE_SECURITY.md).
