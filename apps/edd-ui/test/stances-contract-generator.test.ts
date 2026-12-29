// The generator must stop at a schema that it can't express exactly, instead of weakening the contract.
import { expect, test } from "bun:test";
import { compile, generate } from "../../../scripts/generate-stance-contract";

const bounded = { type: "integer", format: "uint16", minimum: 0, maximum: 65535 };
const object = (field: unknown) => ({ type: "object", properties: { field }, required: ["field"] });

test("the supported subset compiles", () => {
	expect(compile(bounded).type).toBe("number");
	expect(compile({ type: ["string", "null"] }).type).toBe("(string) | (null)");
	expect(compile(object({ type: "string" })).type).toBe('{ "field": string; }');
});

test.each<[string, unknown, string]>([
	["a u64", { type: "integer", format: "uint64", minimum: 0 }, "integer schema needs explicit safe bounds"],
	["an i64", { type: "integer", format: "int64" }, "integer schema needs explicit safe bounds"],
	["bounds beyond the safe integers", { ...bounded, maximum: 2 ** 53 }, "integer schema needs explicit safe bounds"],
	["a u64 with safe bounds", { ...bounded, format: "uint64" }, "unsupported integer format: uint64"],
	["a float", { type: "number", format: "double" }, "unsupported schema type: number"],
	["any value", true, "expected schema object"],
	["no type", {}, "unsupported schema type: undefined"],
	["an array of any value", { type: "array", items: true }, "expected schema object"],
	["a limit on a string", { type: "string", maxLength: 5 }, "unsupported schema keyword: maxLength"],
	["a format of a string", { type: "string", format: "uuid" }, "unsupported schema keyword: format"],
	["a limit on an array", { type: "array", items: { type: "string" }, maxItems: 5 }, "unsupported schema keyword: maxItems"],
	["a flattened type", { ...object({ type: "string" }), allOf: [{ type: "object" }] }, "unsupported schema keyword: allOf"],
	["fields beside a reference", { ...object({ type: "string" }), $ref: "#/$defs/Other" }, "unsupported schema keyword: type"],
	["a reference to elsewhere", { $ref: "https://example.com/schema" }, "unsupported reference: https://example.com/schema"],
	["a map", { type: "object", additionalProperties: { type: "string" } }, "typed additional properties not supported"],
	["a required field without a schema", { type: "object", required: ["field"] }, "unknown required property"],
	["numbers as an enum", { enum: [1, 2] }, "only string enum literals are supported"],
])("%s stops the generation, at the root and inside a field", (_name, schema, message) => {
	expect(() => compile(schema)).toThrow(message);
	expect(() => compile(object(schema))).toThrow(message);
	expect(() => generate({ ...object({ $ref: "#/$defs/Part" }), $defs: { Part: schema } }, "Response")).toThrow(message);
});

test("names that TypeScript could confuse stop the generation", () => {
	const text = { type: "string" };
	expect(() => generate({ ...text, $defs: { Response: text } }, "Response")).toThrow("root name duplicates a definition");
	expect(() => generate({ ...text, $defs: { "Not-a-name": text } }, "Response")).toThrow("unsupported schema name: Not-a-name");
});
