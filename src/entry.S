.option arch, +a

.section .text.entry, "ax", %progbits
.globl _start
_start:
    csrw    mie, zero
    csrw    mscratch, zero

    // Preserve incoming boot arguments (a0 = hart_id, a1 = dtb, a2 = dynamic_info) per hart.
    mv      s0, a0
    mv      s1, a1
    mv      s2, a2

    // Compute relocation delta s3 = RELOADER_BASE - runtime(_start).
    lla     t0, _start
    li      t1, {RELOADER_BASE}
    sub     s3, t1, t0

    // Elect one bootstrap hart atomically in low memory.
    lla     t0, _election_flag
    li      t1, 1
    amoswap.w.aq t1, t1, 0(t0)
    bnez    t1, _wait_reloc

    // Winner: relocate image from runtime(_start)..runtime(__image_end) to RELOADER_BASE.
    beqz    s3, 2f
    lla     t0, _start
    lla     t2, __image_end
    li      t1, {RELOADER_BASE}
    bltu    t1, t0, 1f

    // dst > src: copy backward to safely handle overlapping ranges.
    sub     t4, t2, t0
    add     t1, t1, t4
11:
    bgeu    t0, t2, 2f
    addi    t2, t2, -8
    addi    t1, t1, -8
    ld      t3, 0(t2)
    sd      t3, 0(t1)
    j       11b

1:
    bgeu    t0, t2, 2f
    ld      t3, 0(t0)
    sd      t3, 0(t1)
    addi    t0, t0, 8
    addi    t1, t1, 8
    j       1b

2:
    // Zero BSS at RELOADER_BASE before releasing secondary harts.
    lla     t0, __bss_start
    add     t0, t0, s3
    lla     t1, __bss_end
    add     t1, t1, s3
3:
    bgeu    t0, t1, 4f
    sd      zero, 0(t0)
    addi    t0, t0, 8
    j       3b

4:
    .if {CACHE_FLUSH_ASM} == 1
    // Flush T-Head D-cache over [RELOADER_BASE .. RELOADER_BASE + bss_end) when mvendorid == 0x5b7.
    csrr    t0, mvendorid
    li      t1, 0x5b7
    bne     t0, t1, 6f
    li      a0, {RELOADER_BASE}
    li      t2, -({CACHE_LINE_SIZE})
    and     a0, a0, t2
    lla     t1, __bss_end
    add     t1, t1, s3
    li      t3, {CACHE_LINE_SIZE}
5:
    bgeu    a0, t1, 10f
    .word   0x0275000b          // th.dcache.civa a0
    add     a0, a0, t3
    j       5b
10:
    .word   0x01b0000b          // th.sync.is
    .elseif {CACHE_FLUSH_ASM} == 2
    // Flush D-cache using RISC-V Zicbom cbo.clean over [RELOADER_BASE .. RELOADER_BASE + bss_end).
    li      a0, {RELOADER_BASE}
    li      t2, -({CACHE_LINE_SIZE})
    and     a0, a0, t2
    lla     t1, __bss_end
    add     t1, t1, s3
    li      t3, {CACHE_LINE_SIZE}
5:
    bgeu    a0, t1, 6f
    .word   0x0015200f          // cbo.clean (a0)
    add     a0, a0, t3
    j       5b
    .endif

6:
    fence   rw, rw
    fence.i

    // Publish relocation completion in low memory, then jump to RELOADER_BASE.
    lla     t0, _reloc_done
    li      t1, 1
    amoswap.w.rl zero, t1, 0(t0)

    lla     t0, _boot_high
    add     t0, t0, s3
    jr      t0

_wait_reloc:
    lla     t0, _reloc_done
7:
    lw      t1, 0(t0)
    beqz    t1, 7b
    fence   r, rw
    fence.i

    lla     t0, _secondary_high
    add     t0, t0, s3
    jr      t0

    .balign 4
_election_flag:
    .word   0
_reloc_done:
    .word   0

.section .text, "ax", %progbits
_boot_high:
    lla     t0, ARRIVED_HIGH
    li      t1, 1
    amoadd.w.aqrl zero, t1, 0(t0)

    lla     sp, __stack_top
    mv      a0, s0
    mv      a1, s1
    mv      a2, s2
    call    rust_main

    fence   r, rw
    fence.i
    mv      a0, s0
    mv      a1, s1
    mv      a2, s2
    csrw    mscratch, zero
    csrw    mie, zero
    li      t0, {TARGET_BASE}
    jr      t0

_secondary_high:
    lla     t0, ARRIVED_HIGH
    li      t1, 1
    amoadd.w.aqrl zero, t1, 0(t0)

    lla     t0, GO_TARGET
8:
    lw      t1, 0(t0)
    beqz    t1, 8b
    fence   r, rw
    fence.i

    mv      a0, s0
    mv      a1, s1
    mv      a2, s2
    csrw    mscratch, zero
    csrw    mie, zero
    li      t0, {TARGET_BASE}
    jr      t0
