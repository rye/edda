//! A search for named types and tuples at any depth of another type.
use rustdoc_types::{
	AssocItemConstraintKind, FunctionSignature, GenericArg, GenericArgs, GenericBound, Path, Term,
	Type,
};

#[derive(Clone, Copy)]
pub(super) struct Test<'a> {
	pub(super) path: &'a dyn Fn(&Path) -> bool,
	/// Whether `Self` is one of the types. It has no path.
	pub(super) own: bool,
	pub(super) tuple: &'a dyn Fn(&[Type]) -> bool,
}

pub(super) fn in_type(kind: &Type, test: Test<'_>) -> bool {
	match kind {
		Type::ResolvedPath(path) => in_path(path, test),
		Type::DynTrait(object) => object.traits.iter().any(|part| in_path(&part.trait_, test)),
		Type::ImplTrait(bounds) => in_bounds(bounds, test),
		Type::FunctionPointer(pointer) => in_signature(&pointer.sig, test),
		Type::Tuple(kinds) => (test.tuple)(kinds) || kinds.iter().any(|kind| in_type(kind, test)),
		Type::Slice(type_)
		| Type::Array { type_, .. }
		| Type::Pat { type_, .. }
		| Type::RawPointer { type_, .. }
		| Type::BorrowedRef { type_, .. } => in_type(type_, test),
		Type::QualifiedPath {
			args,
			self_type,
			trait_,
			..
		} => {
			in_type(self_type, test)
				|| trait_.as_ref().is_some_and(|path| in_path(path, test))
				|| args.as_ref().is_some_and(|args| in_arguments(args, test))
		}
		Type::Generic(name) => test.own && name == "Self",
		Type::Primitive(_) | Type::Infer => false,
	}
}

fn in_path(path: &Path, test: Test<'_>) -> bool {
	(test.path)(path)
		|| path
			.args
			.as_ref()
			.is_some_and(|args| in_arguments(args, test))
}

fn in_arguments(arguments: &GenericArgs, test: Test<'_>) -> bool {
	match arguments {
		GenericArgs::AngleBracketed { args, constraints } => {
			args.iter()
				.any(|arg| matches!(arg, GenericArg::Type(kind) if in_type(kind, test)))
				|| constraints
					.iter()
					.any(|constraint| match &constraint.binding {
						AssocItemConstraintKind::Equality(Term::Type(kind)) => in_type(kind, test),
						AssocItemConstraintKind::Equality(Term::Constant(_)) => false,
						AssocItemConstraintKind::Constraint(bounds) => in_bounds(bounds, test),
					})
		}
		GenericArgs::Parenthesized { inputs, output } => {
			inputs.iter().chain(output).any(|kind| in_type(kind, test))
		}
		GenericArgs::ReturnTypeNotation => false,
	}
}

fn in_bounds(bounds: &[GenericBound], test: Test<'_>) -> bool {
	bounds.iter().any(
		|bound| matches!(bound, GenericBound::TraitBound { trait_, .. } if in_path(trait_, test)),
	)
}

fn in_signature(signature: &FunctionSignature, test: Test<'_>) -> bool {
	let inputs = signature.inputs.iter().map(|(_, kind)| kind);
	inputs
		.chain(&signature.output)
		.any(|kind| in_type(kind, test))
}

/// The types between the angle brackets of a path.
pub(super) fn arguments(path: &Path) -> impl Iterator<Item = &Type> {
	let arguments = match path.args.as_deref() {
		Some(GenericArgs::AngleBracketed { args, .. }) => args.as_slice(),
		_ => &[],
	};
	arguments.iter().filter_map(|argument| match argument {
		GenericArg::Type(kind) => Some(kind),
		_ => None,
	})
}
