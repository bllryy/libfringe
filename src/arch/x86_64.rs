// This file is part of libfringe, a low-level green threading library.
// Copyright (c) edef <edef@edef.eu>,
//               whitequark <whitequark@whitequark.org>
//               Amanieu d'Antras <amanieu@gmail.com>
// Licensed under the Apache License, Version 2.0, <LICENSE-APACHE or
// http://apache.org/licenses/LICENSE-2.0> or the MIT license <LICENSE-MIT or
// http://opensource.org/licenses/MIT>, at your option. This file may not be
// copied, modified, or distributed except according to those terms.

// To understand the code in this file, keep in mind these two facts:
// * x86_64 SysV C ABI has a "red zone": 128 bytes under the top of the stack
//   that is defined to be unmolested by signal handlers, interrupts, etc.
//   Leaf functions can use the red zone without adjusting rsp or rbp.
// * x86_64 SysV C ABI requires the stack to be aligned at function entry,
//   so that (%rsp+8) is a multiple of 16. Aligned operands are a requirement
//   of SIMD instructions, and making this the responsibility of the caller
//   avoids having to maintain a frame pointer, which is necessary when
//   a function has to realign the stack from an unknown state.
// * x86_64 SysV C ABI passes the first argument in %rdi. We also use %rdi
//   to pass a value while swapping context; this is an arbitrary choice
//   (we clobber all registers and could use any of them) but this allows us
//   to reuse the swap function to perform the initial call. We do the same
//   thing with %rsi to pass the stack pointer to the new context.
//
// To understand the DWARF CFI code in this file, keep in mind these facts:
// * CFI is "call frame information"; a set of instructions to a debugger or
//   an unwinder that allow it to simulate returning from functions. This implies
//   restoring every register to its pre-call state, as well as the stack pointer.
// * CFA is "call frame address"; the value of stack pointer right before the call
//   instruction in the caller. Everything strictly below CFA (and inclusive until
//   the next CFA) is the call frame of the callee. This implies that the return
//   address is the part of callee's call frame.
// * Logically, DWARF CFI is a table where rows are instruction pointer values and
//   columns describe where registers are spilled (mostly using expressions that
//   compute a memory location as CFA+n). A .cfi_offset pseudoinstruction changes
//   the state of a column for all IP numerically larger than the one it's placed
//   after. A .cfi_def_* pseudoinstruction changes the CFA value similarly.
// * Simulating return is as easy as restoring register values from the CFI table
//   and then setting stack pointer to CFA.
//
// A high-level overview of the function of the trampolines when unwinding is:
// * The 2nd init trampoline puts a controlled value (written in swap to `new_cfa`)
//   into %rbp. This is then used as the CFA for the 1st trampoline.
// * This controlled value points to the bottom of the stack of the parent context,
//   which holds the saved %rbp and return address from the call to swap().
// * The 1st init trampoline tells the unwinder to restore %rbp and its return
//   address from the stack frame at %rbp (in the parent stack), thus continuing
//   unwinding at the swap call site instead of falling off the end of context stack.
use stack::Stack;

pub const STACK_ALIGNMENT: usize = 16;

#[derive(Debug, Clone, Copy)]
#[repr(transparent)]
pub struct StackPointer(*mut usize);

// Stack layout of a suspended context, from the saved stack pointer upwards:
//
//   [sp+0]  saved %r15
//   [sp+8]  saved %r14
//   [sp+16] saved %r13
//   [sp+24] saved %r12
//   [sp+32] saved %rbx
//   [sp+40] saved %rbp   <- this address is what gets written to the CFA slot
//   [sp+48] return address
//
// The switch is an ordinary `extern "C-unwind"` call into the naked
// `swap_trampoline`, rather than inline `asm!`: that way the compiler knows that
// a panic in the other context may unwind out of it and emits landing pads
// (inline asm that may unwind is not stable yet). It also means only the
// callee-saved registers have to be preserved by hand.

#[cfg(not(target_vendor = "apple"))]
#[unsafe(naked)]
unsafe extern "C-unwind" fn trampoline_1() {
  core::arch::naked_asm!(
    r#"
      .cfi_startproc
      # gdb has a hardcoded check that rejects backtraces where frame addresses
      # do not monotonically decrease. It is turned off if the function is called
      # "__morestack" and that is hardcoded. So, to make gdb backtraces match
      # the actual unwinder behavior, we call ourselves "__morestack" and mark
      # the symbol as local; it shouldn't interfere with anything.
    __morestack:
    .local __morestack

      # Set up the first part of our DWARF CFI linking stacks together. When
      # we reach this function from unwinding, %rbp will be pointing at the bottom
      # of the parent linked stack. This link is set each time swap() is called.
      # When unwinding the frame corresponding to this function, a DWARF unwinder
      # will use %rbp+16 as the next call frame address, restore return address
      # from CFA-8, %rbp from CFA-16 and the other callee-saved registers below
      # that. This mirrors what `swap_trampoline` pushes.
      .cfi_def_cfa %rbp, 16
      .cfi_offset %rbp, -16
      .cfi_offset %rbx, -24
      .cfi_offset %r12, -32
      .cfi_offset %r13, -40
      .cfi_offset %r14, -48
      .cfi_offset %r15, -56

      # This nop is here so that the initial swap doesn't return to the start
      # of the trampoline, which confuses the unwinder since it will look for
      # frame information in the previous symbol rather than this one. It is
      # never actually executed.
      nop

      # Stack unwinding in some versions of libunwind doesn't seem to like
      # 1-byte symbols, so we add a second nop here. This instruction isn't
      # executed either, it is only here to pad the symbol size.
      nop

    .Lmorestack_end:
    .size __morestack, .Lmorestack_end-__morestack
      .cfi_endproc
    "#,
    options(att_syntax))
}

#[cfg(target_vendor = "apple")]
#[unsafe(naked)]
unsafe extern "C-unwind" fn trampoline_1() {
  core::arch::naked_asm!(
    r#"
      .cfi_startproc
    # Identical to the above, except avoids .local/.size that aren't available on Mach-O.
    __morestack:
    .private_extern __morestack
      .cfi_def_cfa %rbp, 16
      .cfi_offset %rbp, -16
      .cfi_offset %rbx, -24
      .cfi_offset %r12, -32
      .cfi_offset %r13, -40
      .cfi_offset %r14, -48
      .cfi_offset %r15, -56
      nop
      nop
      .cfi_endproc
    "#,
    options(att_syntax))
}

#[unsafe(naked)]
unsafe extern "C-unwind" fn trampoline_2() {
  core::arch::naked_asm!(
    r#"
      .cfi_startproc
      # Set up the second part of our DWARF CFI.
      # When unwinding the frame corresponding to this function, a DWARF unwinder
      # will restore %rbp (and thus CFA of the first trampoline) from the stack slot.
      # This stack slot is updated every time swap() is called to point to the bottom
      # of the stack of the context switch just switched from.
      .cfi_def_cfa %rbp, 16
      .cfi_offset %rbp, -16

      # This nop is here so that the return address of the swap trampoline
      # doesn't point to the start of the symbol. This confuses gdb's backtraces,
      # causing them to think the parent function is trampoline_1 instead of
      # trampoline_2.
      nop

      # Call the provided function.
      call    *16(%rsp)
      .cfi_endproc
    "#,
    options(att_syntax))
}

pub unsafe fn init(stack: &dyn Stack, f: unsafe extern "C-unwind" fn(usize, StackPointer) -> !) -> StackPointer {
  unsafe fn push(sp: &mut StackPointer, val: usize) {
    sp.0 = sp.0.offset(-1);
    *sp.0 = val
  }

  // We set up the stack in a somewhat special way so that to the unwinder it
  // looks like trampoline_1 has called trampoline_2, which has in turn called
  // swap_trampoline.
  //
  // There are 2 call frames in this setup, each containing the return address
  // followed by the %rbp value for that frame. This setup supports unwinding
  // using DWARF CFI as well as the frame pointer-based unwinding used by tools
  // such as perf or dtrace.
  let mut sp = StackPointer(stack.base() as *mut usize);

  push(&mut sp, 0 as usize); // Padding to ensure the stack is properly aligned
  push(&mut sp, f as *const () as usize); // Function that trampoline_2 should call

  // Call frame for trampoline_2. The CFA slot is updated by swap_trampoline
  // each time a context switch is performed.
  push(&mut sp, trampoline_1 as *const () as usize + 2); // Return after the 2 nops
  push(&mut sp, 0xdeaddeaddead0cfa);        // CFA slot

  // Call frame for swap_trampoline. We set up the %rbp value to point to the
  // parent call frame.
  let frame = sp;
  push(&mut sp, trampoline_2 as *const () as usize + 1); // Entry point, skip initial nop
  push(&mut sp, frame.0 as usize);          // Pointer to parent call frame
  for _ in 0..5 { push(&mut sp, 0) }        // Initial %rbx, %r12-%r15

  sp
}

#[repr(C)]
struct SwapResult(usize, *mut usize);

// Arguments: %rdi = value to pass, %rsi = stack pointer of the new context,
// %rdx = CFA slot of the new stack. Returns the passed value in %rax and the
// stack pointer of the context that switched away in %rdx. The same values are
// also left in %rdi and %rsi, which is how trampoline_2 hands them to the
// context function as its arguments.
#[unsafe(naked)]
unsafe extern "C-unwind" fn swap_trampoline(_arg: usize, _new_sp: *mut usize,
                                            _new_cfa: *mut usize) -> SwapResult {
  core::arch::naked_asm!(
    r#"
      .cfi_startproc
      # Save frame pointer explicitly; the unwinder uses it to find CFA of
      # the caller, and so it has to have the correct value immediately after
      # the call instruction that invoked the trampoline.
      pushq   %rbp
      .cfi_adjust_cfa_offset 8
      .cfi_rel_offset %rbp, 0

      # Link the call stacks together by writing the current stack bottom
      # address to the CFA slot in the new stack.
      movq    %rsp, (%rdx)

      # Save the remaining callee-saved registers.
      pushq   %rbx
      pushq   %r12
      pushq   %r13
      pushq   %r14
      pushq   %r15

      # Switch to the new stack, keeping the old stack pointer in %rsi/%rdx
      # and the passed value in %rdi/%rax.
      movq    %rsp, %rax
      movq    %rsi, %rsp
      movq    %rax, %rsi
      movq    %rax, %rdx
      movq    %rdi, %rax

      # Restore callee-saved registers of the new context.
      popq    %r15
      popq    %r14
      popq    %r13
      popq    %r12
      popq    %rbx
      popq    %rbp

      # Return into the new context. Use `pop` and `jmp` instead of a `ret`
      # to avoid return address mispredictions (~8ns per `ret` on Ivy Bridge).
      popq    %rcx
      jmpq    *%rcx
      .cfi_endproc
    "#,
    options(att_syntax))
}

#[inline(always)]
pub unsafe fn swap(arg: usize, new_sp: StackPointer,
                   new_stack: Option<&dyn Stack>) -> (usize, StackPointer) {
  // Address of the topmost CFA stack slot.
  let mut dummy: usize = 0;
  let new_cfa = if let Some(new_stack) = new_stack {
    (new_stack.base() as *mut usize).offset(-4)
  } else {
    // Just pass a dummy pointer if we aren't linking the stack
    &mut dummy
  };

  let SwapResult(ret, ret_sp) = swap_trampoline(arg, new_sp.0, new_cfa);
  (ret, StackPointer(ret_sp))
}
