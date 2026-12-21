// This file is part of libfringe, a low-level green threading library.
// Copyright (c) edef <edef@edef.eu>
// Licensed under the Apache License, Version 2.0, <LICENSE-APACHE or
// http://apache.org/licenses/LICENSE-2.0> or the MIT license <LICENSE-MIT or
// http://opensource.org/licenses/MIT>, at your option. This file may not be
// copied, modified, or distributed except according to those terms.
use core::arch::asm;

use stack;

/// Valgrind memcheck client request IDs (vg_clientrequests.h).
const STACK_REGISTER: usize = 0x1501;
const STACK_DEREGISTER: usize = 0x1502;

#[cfg(target_arch = "x86_64")]
type Value = u64;
#[cfg(target_arch = "x86")]
type Value = u32;
#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
compile_error!("the valgrind feature is only supported on x86 and x86-64,
                where valgrind itself runs");

/// Issue a valgrind client request with the given arguments.
///
/// Valgrind's VEX recognizes client requests by an exact 16-byte instruction
/// sequence: four no-op rotates of the request register (which together
/// rotate by 128 bits, leaving it unchanged) followed by a no-op `xchg`.
/// Vendored from valgrind_request 1.1.0 (unmaintained, uses removed
/// `#![feature(asm)]`); note the template is Intel syntax, which the
/// integrated assembler accepts.
#[inline(always)]
unsafe fn do_client_request(args: &[Value; 6]) -> Value {
  let result;
  #[cfg(target_arch = "x86_64")]
  asm!("rol rdi, 3
        rol rdi, 13
        rol rdi, 61
        rol rdi, 51
        xchg rbx, rbx",
       lateout("rdx") result,
       in("rax") args.as_ptr() as Value,
       in("rdx") 0 as Value);
  #[cfg(target_arch = "x86")]
  asm!("rol edi, 3
        rol edi, 13
        rol edi, 29
        rol edi, 19
        xchg ebx, ebx",
       lateout("edx") result,
       in("eax") args.as_ptr() as Value,
       in("edx") 0 as Value);
  result
}

#[derive(Debug)]
pub struct StackId(Value);

impl StackId {
  #[inline(always)]
  pub fn register<Stack: stack::Stack>(stack: &Stack) -> StackId {
    unsafe {
      StackId(do_client_request(&[STACK_REGISTER as Value,
                                 stack.limit() as usize as Value,
                                 stack.base() as usize as Value,
                                 0, 0, 0]))
    }
  }
}

impl Drop for StackId {
  #[inline(always)]
  fn drop(&mut self) {
    unsafe { do_client_request(&[STACK_DEREGISTER as Value, self.0, 0, 0, 0, 0]) };
  }
}