//! Low-level handling of 16550a UART
//! http://byterunner.com/16550.html

// See also https://osblog.stephenmarz.com/ch2.html

use bit_field::BitField;

use crate::memory::Address;
use crate::trap;

pub struct Uart {
    base_address: Address,
    receiver: Option<&'static mut dyn UartReceiver>,
}

const LCR: usize = 3; // line control register
const LCR_EIGHT_BITS: u8 = 0b11;
const FCR: usize = 2; // FIFO control register
const FCR_FIFO_ENABLE: u8 = 0b1;
const IER: usize = 1; // interrupt enable register
const IER_DISABLE: u8 = 0b00000000;
const IER_RECEIVE_ENABLE: u8 = 0b01;
const IER_TRANSMIT_ENABLE: u8 = 0b10;
const RHR: usize = 0; // receive holding register (input)
const THR: usize = 0; // transmit holding register (output)
const LSR: usize = 5; // line status register
const LSR_RETRIEVE_DATA_READY_BIT: usize = 0;
const LSR_TRANSMIT_HOLDING_EMPTY_BIT: usize = 5;

// FIXME: this breaks if attempting to print too much at once

impl Uart {
    /// UART is memory-mapped, accepts base address of UART device in memory
    pub fn new(base_address: Address) -> Uart {
        Uart {
            base_address,
            receiver: None,
        }
    }

    fn mem_ptr(&self) -> *mut u8 {
        self.base_address.as_byte_ptr_mut()
    }

    pub fn init(&mut self) {
        let ptr = self.mem_ptr();
        unsafe {
            // Disable interrupts
            ptr.add(IER).write_volatile(IER_DISABLE);
            // Set word length to 8 bits
            ptr.add(LCR).write_volatile(LCR_EIGHT_BITS);
            // Enable FIFO
            ptr.add(FCR).write_volatile(FCR_FIFO_ENABLE);
            // Enable transmit and receive interrupts
            ptr.add(IER)
                .write_volatile(IER_TRANSMIT_ENABLE | IER_RECEIVE_ENABLE);
            // TODO: baude/divisor
        }
    }

    /// UART will notify its listener when new characters arrive
    // TODO: replace with single-producer-multiple-consumers (spmc) / bus instead?
    pub fn add_input_receiver(&mut self, receiver: &'static mut dyn UartReceiver) {
        self.receiver = Some(receiver);
    }

    fn can_write_to_lcr(&self) -> bool {
        let ptr = self.mem_ptr();
        unsafe {
            ptr.add(LSR)
                .read_volatile()
                .get_bit(LSR_TRANSMIT_HOLDING_EMPTY_BIT)
        }
    }

    /// Suitable for kernel use as it does not use interrupts
    pub fn putc_sync(&self, ch: char) {
        // TODO: see xv6 for interrupts, buffers, locks, and more. separate impl for kernel code and non-kernel code
        trap::without_interrupts(|| {
            let ptr = self.mem_ptr();
            while !self.can_write_to_lcr() {}
            unsafe {
                ptr.add(THR).write_volatile(ch as u8);
            }
        });
    }

    /// Suitable for kernel use as it does not use interrupts
    pub fn puts_sync(&self, s: &str) {
        for char in s.chars() {
            if char == '\n' {
                // for a new line char, add both \n and a carriage return
                self.putc_sync('\r');
            }
            self.putc_sync(char)
        }
    }

    // TODO: interrupt-based read flow

    /// Read one character from UART
    fn getc(&self) -> Option<char> {
        let ptr = self.mem_ptr();
        unsafe {
            let has_data = ptr
                .add(LSR)
                .read_volatile()
                .get_bit(LSR_RETRIEVE_DATA_READY_BIT);
            if (has_data) {
                Some(ptr.add(RHR).read_volatile() as char)
            } else {
                None
            }
        }
    }

    pub fn handle_interrupt(&mut self) {
        while let Some(ch) = self.getc() {
            // TODO: handle new char
            if let Some(receiver) = &mut self.receiver {
                receiver.receive_uart_char(ch);
            }
        }
        // TODO: notify console?
    }

    // TODO: read input

    // TODO: buffering / queue based read&write for non-kernel use
}

pub trait UartReceiver {
    fn receive_uart_char(&mut self, ch: char);
}
