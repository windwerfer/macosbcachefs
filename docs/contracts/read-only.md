# Read-only contract

Nothing we ship changes a bcachefs filesystem, whatever the image contains and however the program ends.

1. **The device is opened for reading only.** No code path opens it any other way. Asking the block layer
   for write access returns `EACCES`.
2. **The block layer has no write.** Every request except a read, or a flush that carries no data, fails and
   is reported.
3. **The engine is opened read-only and without changes**, through one function that all front ends use. A
   journal that needs replay is replayed in memory.
4. **A mount refuses every change** with a read-only error; it does not pretend to succeed.
5. **No repair.** We report damage, we do not fix it.

## Checked by

- Unit tests of rules 1 and 2 in the block layer.
- Every image test compares the image's sha256 before and after.
- Real disks: Linux compares hashes of the partition before and after the Mac read it.
