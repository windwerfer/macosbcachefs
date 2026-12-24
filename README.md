# macosbcachefs

A read-only reader for [bcachefs](https://bcachefs.org) filesystems on macOS. **Nothing usable yet.**

It will be a userspace port of [bcachefs-tools](https://github.com/koverstreet/bcachefs-tools): the same
engine that runs on Linux, with a small macOS layer below it. First a command-line reader, then a
read-only mount in Finder. It never writes to the disk it reads.

- Where it stands: [HANDOFF.md](HANDOFF.md), proved facts in [docs/works.md](docs/works.md)
- The plan: [ROADMAP.md](ROADMAP.md)
- Contributing, for humans and AI agents: [AGENTS.md](AGENTS.md)

**macOS does not know bcachefs** and may offer to initialize such a disk. Choose Ignore or Eject:
initializing erases it.

Most code and documents here are written by AI agents, directed by Thomas Barth.

## Licence

GPL-2.0-only, as bcachefs. See [LICENSE](LICENSE).
