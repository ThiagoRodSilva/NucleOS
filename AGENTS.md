# AGENTS.md

Bare-metal x86_64 kernel in `no_std`/`no_main` Rust (crate `os`) plus a small UEFI
loader (`boot-efi/`). No host code, no Rust test harness — tests run inside QEMU.
Everything below was verified against the checked-out tree; where the repo's own
`README.md` disagrees with the scripts, the scripts win.

## Toolchain and build

- `rust-toolchain.toml` pins `nightly-x86_64-pc-windows-gnu`; keep it (the kernel
  needs that toolchain's `ld`).
- `.cargo/config.toml` forces `target = "x86_64-unknown-none"` with
  `relocation-model=static`, `-Tboot.ld` and `--oformat=binary`. So
  `cargo build --release` emits a **flat binary**, not an ELF:
  `target\x86_64-unknown-none\release\os`. Don't "fix" the missing ELF wrapper.
- Required build order (the payloads feed `tools/build.ps1`):

  ```
  nasm -f bin user\hello.asm -o build\hello.bin
  tar --format ustar -cf build\initrd.tar -C user\initrd .
  cargo build --release
  powershell -File tools\build.ps1   # build\os.img (+ build\esp.img at the end)
  ```

- QEMU is hardcoded to `C:\Program Files\qemu\qemu-system-x86_64.exe`; the OVMF
  firmware is read from `C:\Program Files\qemu\share\`.
- `cargo run` (same runner as `cargo test`) boots the raw binary directly as a
  disk, i.e. **no image header, no user payload, no initrd**. Use
  `tools\run.ps1` for a real boot.

## THE gotcha: every script hardcodes the wrong repo root

`tools\*.ps1` all start with `$root = "C:\Users\Thiago\OS"` (and `build.ps1`,
`make-esp.ps1`, `log-export.ps1` also default parameters to that path). This
checkout is `C:\Users\Thiago\Documents\Rust\NucleOS`, so `tools\run.ps1`,
`run-uefi.ps1`, `qemu.ps1` and **`cargo test`** fail immediately with

```
nasm: fatal: unable to open input file `C:\Users\Thiago\OS\user\hello.asm'
```

Verified workaround that edits nothing in the repo — build the image yourself and
run QEMU yourself (this is what the test runner does internally):

```powershell
$root = $PWD
$bin  = "<output of cargo test --no-run>"   # target\...\debug\build\os\<hash>\out\os-<hash>
nasm -f bin "$root\user\hello.asm" -o "$root\build\hello.bin"
tar --format ustar -cf "$root\build\initrd.tar" -C "$root\user\initrd" .
powershell -File tools\build.ps1 -Artifact $bin -UserBin "$root\build\hello.bin" `
    -Initrd "$root\build\initrd.tar" -Out "$root\build\test.img"
& "C:\Program Files\qemu\qemu-system-x86_64.exe" -display none -serial stdio -m 512M `
    -drive format=raw,file="$root\build\test.img" -device isa-debug-exit,iobase=0xf4,iosize=0x04
# exit 33 = pass, 35 = fail (QEMU exits with (code << 1) | 1)
```

`build\os.img` works with default arguments only after the payload paths are
passed explicitly. Note `build.ps1` also appends the 18-sector persistent-log
region and then calls `make-esp.ps1`; that call fails (non-fatal) while `$root`
is wrong, even though `os.img` was already written.

## Tests

- `cargo test` compiles with `--cfg test`; `src/tests.rs` replaces the whole
  boot (`main.rs` returns into `tests::run()`) and exits via `isa-debug-exit`
  (port 0xF4). No Rust harness exists for this target (`harness = false`).
- A new test goes in a `#[cfg(test)] mod tests` **inside the owning file** *and*
  must be registered in the `TESTS` array in `src/tests.rs` — that list is the
  only thing that runs.
- `panic = "abort"` in both profiles: the first failing assert flushes the log,
  exits 35 and the rest of the suite never runs. The failing test name is on
  serial just before.
- Artifacts for debugging a run on the host: `build\serial-test.log` (raw serial)
  and `build\test.log` (structured log, via `tools\log-export.ps1`).
- `tools\qemu-test.ps1` kills QEMU after 120 s and prints `TESTES: TRAVOU`.

## Debugging the kernel

- `println!` writes **VGA only**; `serial_println!` writes **serial only**. QEMU is
  always started with `-display none`, so VGA output is invisible remotely — the
  shell command `tela` mirrors the visible VGA text to serial. Use it, or you
  will stare at a blank serial log.
- Serial (0x3F8, 115200 8N1) boot markers: `K0..K8` in normal boot, `K4/K5` for
  scheduler, `T0..T4` in the test runner. If output stops at one, that's the
  stage that broke.
- Persistent disk log: `log` shell command (previous session after a reboot),
  `log flush` to force a write; `tools\log-export.ps1 -Image build\os.img`
  decodes it on the host without booting.
- List the shell commands with `help` inside the VM.

## Disk image layout (BIOS/MBR, `build\os.img`)

`sector 0` = 16-bit boot sector at 0x7C00 → `sector 1` = 28-byte image header at
0x7E00 (`magic "KSO!"`, kernel/user/initrd sector+count, `log_sector`) → kernel
(flat, `.text` at 0x8000) → user ELF → initrd tar → 18 log sectors.

- `tools\build.ps1` synthesises the user ELF itself (a single `PT_LOAD` around the
  flat nasm image at `0x1_0000_0000_0000`): the MinGW `ld` cannot link ELF, so
  `user\hello.asm` must stay a `-f bin` rip-relative blob.
- `boot.ld`, `src\image.rs` and `tools\build.ps1` encode the same layout three
  times — change one, change all three.
- The user binary is *inside the kernel's image*; the kernel reads it back over
  ATA (only the boot sector is read by BIOS INT 13h).
- `src\log.rs` has `const` asserts pinning the on-disk 136-byte log line layout;
  `log-export.ps1` mirrors it in PowerShell. Both must move together.

## UEFI path

- `boot-efi/` is a workspace member; `cargo build -p boot-efi --release --target
  x86_64-unknown-uefi` embeds `build\os.img` via `include_bytes!`, so **a new
  kernel always forces a loader rebuild** (`make-esp.ps1` does it unconditionally).
- `boot.ld` orders `.text.uefi_entry` before `.text.entry` so address 0x8000 is
  always the kernel entry the UEFI loader jumps to. Do not reorder `KEEP(...)`.
- `tools\run-uefi.ps1` copies OVMF `.fd` files into `build\` because the ones in
  `C:\Program Files\qemu\share\` are read-only; `-pflash` needs write access.

## Kernel conventions that are easy to get wrong

- Never hold a lock across a possible task switch. All task-table access goes
  through `proc::sched::tasks()` (returns a `TaskGuard` that disables IRQs on
  acquire and restores RFLAGS on drop); `arch::without_interrupts` does the same
  for other locks. The timer IRQ calls `tick() -> wake_sleeping()` and takes that
  lock, so a plain `TASKS.lock()` across a switch deadlocks with IF=0.
- Preemption happens *inside* IRQ0 (single CPU, `switch_to` is called from the
  ISR), not in a scheduler loop.
- `panic_handler` logs through `serial`/`log` only — it must never take the VGA
  lock (the panicking code may already hold it).
- PMM caps real RAM at 512 MiB (QEMU is run with `-m 512M`); don't raise it
  without also raising the QEMU memory.
- Known limits are marked `shortcut:` in the source (`sched`, `vfs`, `pmm`,
  `log`, `interrupts`, `block`). Read them before changing that code.