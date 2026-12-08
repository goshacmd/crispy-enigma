KERNEL_DEBUG_BIN = target/riscv64gc-unknown-none-elf/debug/kernel
QEMU_BLK_DEVICE_OPTS = -global virtio-mmio.force-legacy=false -drive file=disk.img,if=none,format=raw,id=x0 -device virtio-blk-device,drive=x0,bus=virtio-mmio-bus.0
CPUS = 4
RAM = 256M

LLVM_BIN = $(shell rustc --print sysroot)/lib/rustlib/$(shell rustc -vV | awk '/host:/ {print $$2}')/bin

run_built:
	qemu-system-riscv64 -monitor stdio -machine virt -cpu rv64 -smp $(CPUS) -m $(RAM) $(QEMU_BLK_DEVICE_OPTS) -bios none -kernel $(KERNEL_DEBUG_BIN)
# --trace "virtio_*"

run_built_console:
	qemu-system-riscv64 -nographic -serial mon:stdio -append 'console=ttyS0' -machine virt -cpu rv64 -smp $(CPUS) -m $(RAM) $(QEMU_BLK_DEVICE_OPTS) -bios none -kernel $(KERNEL_DEBUG_BIN)
# --trace "virtio_*"

run:
	cargo build && make run_built
# -gdb tcp::1234 -S
# runner = "qemu-system-riscv64 -machine virt -cpu rv64 -smp 4 -m 128M -drive if=none,format=raw,file=hdd.dsk,id=foo -device virtio-blk-device,scsi=off,drive=foo -nographic -serial mon:stdio -bios none -device virtio-rng-device -device virtio-gpu-device -device virtio-net-device -device virtio-tablet-device -device virtio-keyboard-device -kernel "

run_console:
	cargo build && make run_built_console
# -gdb tcp::1234 -S
# runner = "qemu-system-riscv64 -machine virt -cpu rv64 -smp 4 -m 128M -drive if=none,format=raw,file=hdd.dsk,id=foo -device virtio-blk-device,scsi=off,drive=foo -nographic -serial mon:stdio -bios none -device virtio-rng-device -device virtio-gpu-device -device virtio-net-device -device virtio-tablet-device -device virtio-keyboard-device -kernel "

disasm:
	$(LLVM_BIN)/llvm-objdump --demangle --disassemble-all target/riscv64gc-unknown-none-elf/debug/kernel

addr:
	@ADDR="0x$$(echo $(PC) | sed 's/^0x//')"; \
	END=$$(printf "0x%x" $$((ADDR + 32))); \
	$(LLVM_BIN)/llvm-objdump -d -l --demangle --start-address=$$ADDR --stop-address=$$END $(KERNEL_DEBUG_BIN) 2>/dev/null

test_crates:
	cargo test --workspace --exclude kernel
