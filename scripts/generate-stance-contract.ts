// Build-time pilot: compile the small supported subset of Schemars' serialized
// JSON Schema into TypeScript types and predicates. No dynamic code execution
// and no validation library are needed in the browser. Unknown schema keywords
// fail generation rather than quietly weakening a contract.
import { fileURLToPath } from "node:url";

type Schema = Record<string, unknown>;
const literal = (value: unknown) => JSON.stringify(value);
function record(value: unknown): Schema {
	if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("expected schema object");
	return value as Schema;
}
const name = (value: string) => {
	if (!/^[A-Z][A-Za-z0-9_]*$/.test(value)) throw new Error("unsupported schema name: " + value);
	return value;
};

const annotations = ["title", "description", "$schema", "$defs", "default", "examples"];
type Compiled = { type: string; check: (value: string) => string };
/** Throws for anything outside the supported subset. */
export function compile(input: unknown): Compiled {
	const schema = record(input);
	const supported = (...keywords: string[]) => {
		for (const key of Object.keys(schema)) if (![...annotations, ...keywords].includes(key))
			throw new Error("unsupported schema keyword: " + key);
	};
	if ("$ref" in schema) {
		supported("$ref");
		const ref = String(schema.$ref);
		if (!ref.startsWith("#/$defs/")) throw new Error("unsupported reference: " + ref);
		const type = name(ref.slice(8));
		return { type, check: value => `is${type}(${value})` };
	}
	if ("const" in schema || "enum" in schema) {
		supported("type", "const", "enum");
		const values = "const" in schema ? [schema.const] : schema.enum;
		if (!Array.isArray(values) || values.length === 0 || values.some(x => typeof x !== "string"))
			throw new Error("only string enum literals are supported");
		if (schema.type !== undefined && schema.type !== "string") throw new Error("unsupported enum type");
		return { type: values.map(literal).join(" | "), check: value => `(${values.map(x => `${value} === ${literal(x)}`).join(" || ")})` };
	}
	const union = (variants: Compiled[], exact = false): Compiled => ({
		type: variants.map(x => `(${x.type})`).join(" | "),
		check: value => exact ? `([${variants.map(x => x.check(value)).join(", ")}].filter(Boolean).length === 1)`
			: `(${variants.map(x => x.check(value)).join(" || ")})`,
	});
	if ("oneOf" in schema || "anyOf" in schema) {
		const key = "oneOf" in schema ? "oneOf" : "anyOf";
		supported(key);
		const variants = schema[key];
		if (!Array.isArray(variants) || variants.length < 2) throw new Error("expected schema alternatives");
		return union(variants.map(compile), key === "oneOf");
	}
	if (Array.isArray(schema.type)) {
		return union(schema.type.map(type => compile({ ...schema, type })));
	}
	switch (schema.type) {
		case "object": {
			supported("type", "properties", "required", "additionalProperties");
			const required = schema.required ?? [];
			if (!Array.isArray(required) || required.some(x => typeof x !== "string"))
				throw new Error("expected required property names");
			const properties = Object.entries(record(schema.properties ?? {})).map(([key, field]) => [key, compile(field)] as const);
			if (required.some(key => !properties.some(([prop]) => prop === key))) throw new Error("unknown required property");
			if (schema.additionalProperties !== undefined && typeof schema.additionalProperties !== "boolean")
				throw new Error("typed additional properties not supported");
			return {
				type: `{ ${properties.map(([key, field]) => `${literal(key)}${required.includes(key) ? "" : "?"}: ${field.type};`).join(" ")} }`,
				check: value => `(isRecord(${value})${properties.map(([key, field]) => {
					const access = `${value}[${literal(key)}]`;
					const present = `Object.hasOwn(${value}, ${literal(key)})`;
					return ` && (${required.includes(key) ? present + " && " : "!" + present + " || "}${field.check(access)})`;
				}).join("")}${schema.additionalProperties === false ? ` && Object.keys(${value}).every(key => ${literal(properties.map(([key]) => key))}.includes(key))` : ""})`,
			};
		}
		case "array": {
			supported("type", "items");
			const item = compile(schema.items);
			return { type: `Array<${item.type}>`, check: value => `(Array.isArray(${value}) && ${value}.every(item => ${item.check("item")}))` };
		}
		case "integer": {
			supported("type", "format", "minimum", "maximum");
			const { minimum, maximum } = schema;
			// Only a bounded safe-integer wire representation is supported here.
			// An arbitrary u64 must be explicitly serialized as a string instead.
			if (typeof minimum !== "number" || typeof maximum !== "number" ||
				!Number.isSafeInteger(minimum) || !Number.isSafeInteger(maximum) || minimum > maximum)
				throw new Error("integer schema needs explicit safe bounds");
			if (schema.format !== undefined && !["uint8", "uint16", "uint32", "int8", "int16", "int32"].includes(String(schema.format)))
				throw new Error("unsupported integer format: " + schema.format);
			return { type: "number", check: value => `(typeof ${value} === "number" && Number.isSafeInteger(${value}) && ${value} >= ${minimum} && ${value} <= ${maximum})` };
		}
		case "string":
		case "boolean":
			supported("type");
			return { type: schema.type, check: value => `typeof ${value} === "${schema.type}"` };
		case "null":
			supported("type");
			return { type: "null", check: value => `${value} === null` };
		default: throw new Error("unsupported schema type: " + schema.type);
	}
}

export function generate(schema: unknown, rootName: string): string {
	const definitions = record(record(schema).$defs ?? {});
	const names = Object.keys(definitions).sort();
	if (names.includes(rootName)) throw new Error("root name duplicates a definition");
	const types = [...names.map(key => [name(key), compile(definitions[key])] as const), [name(rootName), compile(schema)] as const];
	return "// Generated by scripts/generate-stance-contract.ts. Do not edit.\n" +
		"const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === \"object\" && value !== null && !Array.isArray(value);\n\n" +
		types.map(([type, shape]) => `export type ${type} = ${shape.type};\nexport function is${type}(value: unknown): value is ${type} {\n\treturn ${shape.check("value")};\n}\n`).join("\n");
}

// Tests import the compiler alone, without running Cargo or touching files.
if (import.meta.main) {
	const root = new URL("../", import.meta.url);
	const args = process.argv.slice(2);
	if (args.length && !(args.length === 1 && args[0] === "--check")) throw new Error("usage: bun scripts/generate-stance-contract.ts [--check]");
	const exported = Bun.spawnSync(["cargo", "run", "--quiet", "--locked", "-p", "edd-accounts", "--example", "stances_wire", "--features", "schemars"], {
		cwd: fileURLToPath(root), stderr: "inherit",
	});
	if (exported.exitCode !== 0) throw new Error("could not export Rust stances wire contract");
	const wire = JSON.parse(exported.stdout.toString()) as Record<string, unknown>;
	const files = {
		"apps/edd-ui/src/next/stances/wire.generated.ts": generate(wire.stances, "StancesResponse"),
		"apps/edd-ui/test/fixtures/stances-example.generated.ts": generate(wire.example, "Example"),
		"apps/edd-ui/test/fixtures/stances-wire.generated.json": JSON.stringify({ fixtures: wire.fixtures, examples: wire.exampleFixtures }, null, "\t") + "\n",
	};
	for (const [path, content] of Object.entries(files)) {
		const file = Bun.file(new URL(path, root));
		if (args[0] === "--check") {
			if (!await file.exists() || await file.text() !== content) throw new Error(`stale generated artifact: ${path}; run bun scripts/generate-stance-contract.ts`);
		} else {
			await Bun.write(file, content);
		}
	}
}
