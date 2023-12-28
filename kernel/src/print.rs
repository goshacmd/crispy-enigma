#[macro_export]
macro_rules! print
{
	($($args:tt)+) => ({
			use core::fmt::Write;
      // Using .lock here will make sure that no two consumers try to write to the console concurrently
			let _ = write!($crate::console::get().lock(), $($args)+);
	});
}
#[macro_export]
macro_rules! println
{
	() => ({
		print!("\n")
	});
	($fmt:expr) => ({
		print!(concat!($fmt, "\n"))
	});
	($fmt:expr, $($args:tt)+) => ({
		print!(concat!($fmt, "\n"), $($args)+)
	});
}
