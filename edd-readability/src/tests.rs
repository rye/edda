//! The measurements of small functions, checked by hand.
use super::*;
use functions::Source;

fn read(text: &str) -> Source {
	functions::read(Path::new("example.rs"), text, false).unwrap()
}

fn only(text: &str) -> Function {
	let mut functions = read(text).functions;
	assert_eq!(functions.len(), 1);
	functions.remove(0)
}

#[test]
fn a_table_has_many_ways_and_little_effort() {
	let table = only(
		"fn price(kind: &str) -> u32 {
			match kind { \"a\" => 1, \"b\" => 2, \"c\" => 3, \"d\" => 4, _ => 0 }
		}",
	);
	assert_eq!((table.signals.cyclomatic, table.signals.cognitive), (5, 1));

	let nested = only(
		"fn price(a: bool, b: bool, c: bool) -> u32 {
			if a { if b { if c { return 1; } } }
			0
		}",
	);
	assert_eq!(
		(nested.signals.cyclomatic, nested.signals.cognitive),
		(4, 6)
	);
}

#[test]
fn conditions_and_macros_count_too() {
	let checks = only(
		"fn check(a: u8, b: u8) -> Result<()> {
			ensure!(a > 1 && b > 1 && (a < 9 || b < 9), \"out of range\");
			read(a)?;
			Ok(())
		}",
	);
	assert_eq!(checks.signals.widest_condition, 3);
	assert_eq!(checks.signals.cyclomatic, 5);
	assert_eq!(checks.signals.early_errors, 1);

	let waiting = only(
		"async fn wait(a: A, b: B) {
			tokio::select! {
				_ = a.next() => {}
				_ = b.next(), if b.is_open() => { if a.is_open() { a.close(); } }
			}
		}",
	);
	assert!(waiting.signals.cyclomatic >= 4);
}

#[test]
fn a_name_that_is_used_again_is_another_variable() {
	let shadowed = only(
		"fn twice(value: u8) -> u8 {
			let value = value + 1;
			let other = 1;
			let value = value + other;
			value
		}",
	);
	assert_eq!(shadowed.signals.variables, 3);
	assert_eq!(shadowed.signals.at_once, 2);
}

const PARTS: &str = "
fn both(input: &[u8], extra: u8) -> u32 {
	let kept = input.len();
	let mut sum = 0;
	let mut most = 0;
	let mut least = 255;
	for byte in input {
		sum += u32::from(*byte);
		most = most.max(*byte);
		least = least.min(*byte);
	}
	println!(\"{sum}\");
	println!(\"{most}\");
	println!(\"{least}\");

	let one = extra + 1;
	let two = one + 1;
	let three = two + 1;
	let four = three + 1;
	let five = four + 1;
	let six = five + 1;
	let seven = six + 1;
	let eight = seven + 1;
	let nine = eight + 1;
	let ten = nine + 1;
	let total = u32::from(ten);
	total + u32::try_from(kept).unwrap()
}";

#[test]
fn a_part_with_variables_of_its_own_could_be_a_function() {
	let function = only(PARTS);
	let first = function
		.pieces
		.iter()
		.find(|piece| piece.own.contains(&"sum".into()))
		.unwrap();
	assert_eq!((first.first_line, first.last_line), (4, 14));
	assert_eq!(first.own, ["sum", "most", "least", "byte"]);
	assert_eq!(first.needs, ["input"]);
	assert_eq!(first.gives, Vec::<String>::new());

	let second = function
		.pieces
		.iter()
		.find(|piece| piece.own.contains(&"three".into()))
		.unwrap();
	assert_eq!(second.needs, ["extra", "kept"]);
	assert_eq!(second.gives.len(), 1);
}

#[test]
fn a_part_that_ends_the_function_stays_in_it() {
	let text = PARTS.replace("println!(\"{sum}\");", "if sum == 0 { return 0; }");
	let pieces = only(&text).pieces;
	assert!(
		pieces
			.iter()
			.all(|piece| !piece.own.contains(&"sum".into()))
	);
}

#[test]
fn code_that_the_formatter_skipped_is_found() {
	let text = "fn a() {
\tlet a = call(1, 2);
\tlet b:u8=call(1,2);
\tlet c = json!({\"a\":1,\"b\":[1,2]});
\ttokio::select! {
\t\ta=b.next()=>{}
\t}
        let d = 4;
\tlet e = a == b && c <= d;
}
macro_rules! free { ($a:expr,$b:expr) => {$a=$b} }
";
	let lines: Vec<usize> = read(text).unformatted.into_iter().collect();
	assert_eq!(lines, [3, 6, 8]);
}

#[test]
fn tests_are_left_out_unless_wanted() {
	let text = "fn a() {}
		#[test] fn b() {}
		#[tokio::test] async fn c() {}
		#[cfg(test)] mod tests { fn d() {} }
		struct S;
		impl S { fn e(&self) {} }";
	let names = |tests| -> Vec<String> {
		functions::read(Path::new("example.rs"), text, tests)
			.unwrap()
			.functions
			.into_iter()
			.map(|function| function.name)
			.collect()
	};
	assert_eq!(names(false), ["a", "S::e"]);
	assert_eq!(names(true), ["a", "b", "c", "d", "S::e"]);
	assert!(is_test_file(Path::new("edd-http/tests/serving.rs")));
	assert!(is_test_file(Path::new("edd-accounts/src/move_tests.rs")));
	assert!(!is_test_file(Path::new("edd-http/src/lib.rs")));
}
