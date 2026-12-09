// This file is part of libfringe, a low-level green threading library.
// Copyright (c) edef <edef@edef.eu>
// Licensed under the Apache License, Version 2.0, <LICENSE-APACHE or
// http://apache.org/licenses/LICENSE-2.0> or the MIT license <LICENSE-MIT or
// http://opensource.org/licenses/MIT>, at your option. This file may not be
// copied, modified, or distributed except according to those terms.
#![cfg(target_os = "linux")]
#![feature(test)]
extern crate test;

#[cfg(target_arch = "x86_64")]
#[bench]
fn syscall(b: &mut test::Bencher) {
  b.iter(|| unsafe {
    std::arch::asm!("syscall", inout("rax") 102usize => _,
                    out("rcx") _, out("r11") _);
  });
}

#[cfg(target_arch = "x86")]
#[bench]
fn syscall(b: &mut test::Bencher) {
  b.iter(|| unsafe {
    std::arch::asm!("int 0x80", inout("eax") 24usize => _);
  });
}
