# Offline builds

Offline mode means custom-os must not contact a module source remote. It is a
stronger source-resolution condition, not a claim that the whole host is
network-sandboxed. Cargo also needs its own locked dependencies available in the
local Cargo cache.

## Prepare online

Resolve symbolic selectors, write the lock, and populate the Git module cache:

```console
custom-os module install \
  'git+https://github.com/example/custom-os-modules?tag=v0.1.0&subdir=greeting'
custom-os module lock
custom-os module fetch
custom-os module verify --all
```

## Use offline

```console
custom-os module fetch --offline
custom-os build --locked --offline
```

The v0.2 build contract requires `--offline` to propagate offline behavior to
source resolution and Cargo. On an unreleased development checkout, confirm the
flag with `custom-os build --help` and a network-denied integration test; do not
infer offline safety from a successful online build.

An offline Git source needs:

- canonical `custom-os.lock` with a full commit and expected content hash;
- a matching valid cache entry keyed by repository/commit/subdirectory; and
- all pinned Cargo dependencies already available locally.

Offline mode never resolves `HEAD`, tags, or branches. It reuses the exact
commit from the lock and rehashes the cache entry. Missing/corrupt entries fail
with a specific cache error instead of falling back to the network.

Path sources do not need a network but remain mutable and are rehashed.
`modules.policy.allow_network = false` can make network denial the project
default. `custom-os clean` removes project `.custom-os` artifacts only; it does
not remove the global Git cache.

The Linux cache is `$XDG_CACHE_HOME/custom-os/git`, or
`$HOME/.cache/custom-os/git` when `XDG_CACHE_HOME` is unset. Cache paths are not
portable identity and never appear in the lock.

See [Module sources](MODULE_SOURCES.md) and [Lock file](LOCKFILE.md).
