import { mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
//#region src/lib/iec-syntax.ts
/** A STRING literal, `'...'`: `$` escapes the character after it - `$'`
* is a quote inside the string, `$$` a dollar, `$N` a newline, `$E9` a
* character by its code (whose second digit is an ordinary character).
* Not `\`, which is C's, and not a doubled `''`, which is SQL's: both
* were here, in three readers, each ending `'it$'s'` at its `$'`.
* Never across a line - an IEC string cannot hold a raw newline, and an
* unclosed quote while typing must not swallow the rest of the file. */
var ST_STRING = String.raw`'(?:[^'$\n]|\$.)*'`;
/** A WSTRING literal, `"..."`, with the same `$` escapes (`$"` a quote). */
var ST_WSTRING = String.raw`"(?:[^"$\n]|\$.)*"`;
//#endregion
//#region src/lib/editor/st-language.ts
var POU_KEYWORDS = [
	"PROGRAM",
	"END_PROGRAM",
	"FUNCTION_BLOCK",
	"END_FUNCTION_BLOCK",
	"FUNCTION",
	"END_FUNCTION",
	"TYPE",
	"END_TYPE",
	"STRUCT",
	"END_STRUCT",
	"CONFIGURATION",
	"END_CONFIGURATION",
	"RESOURCE",
	"END_RESOURCE",
	"TASK"
];
var VAR_KEYWORDS = [
	"VAR",
	"VAR_INPUT",
	"VAR_OUTPUT",
	"VAR_IN_OUT",
	"VAR_TEMP",
	"VAR_GLOBAL",
	"VAR_EXTERNAL",
	"VAR_ACCESS",
	"END_VAR",
	"RETAIN",
	"NON_RETAIN",
	"CONSTANT",
	"AT"
];
var CONTROL_KEYWORDS = [
	"IF",
	"THEN",
	"ELSIF",
	"ELSE",
	"END_IF",
	"CASE",
	"OF",
	"END_CASE",
	"FOR",
	"TO",
	"BY",
	"DO",
	"END_FOR",
	"WHILE",
	"END_WHILE",
	"REPEAT",
	"UNTIL",
	"END_REPEAT",
	"EXIT",
	"RETURN",
	"CONTINUE"
];
var OPERATOR_KEYWORDS = [
	"AND",
	"OR",
	"XOR",
	"NOT",
	"MOD"
];
var TYPE_KEYWORDS = [
	"BOOL",
	"SINT",
	"INT",
	"DINT",
	"LINT",
	"USINT",
	"UINT",
	"UDINT",
	"ULINT",
	"REAL",
	"LREAL",
	"TIME",
	"DATE",
	"TOD",
	"TIME_OF_DAY",
	"DT",
	"DATE_AND_TIME",
	"STRING",
	"WSTRING",
	"CHAR",
	"BYTE",
	"WORD",
	"DWORD",
	"LWORD",
	"ARRAY"
];
var LITERAL_KEYWORDS = [
	"TRUE",
	"FALSE",
	"NULL"
];
var keywords = [
	...POU_KEYWORDS,
	...VAR_KEYWORDS,
	...CONTROL_KEYWORDS,
	...OPERATOR_KEYWORDS
];
var typeKeywords = TYPE_KEYWORDS;
var literalKeywords = LITERAL_KEYWORDS;
var monarchLanguage = {
	defaultToken: "",
	ignoreCase: true,
	keywords: [
		...POU_KEYWORDS,
		...VAR_KEYWORDS,
		...CONTROL_KEYWORDS
	],
	operatorKeywords: OPERATOR_KEYWORDS,
	typeKeywords: TYPE_KEYWORDS,
	literalKeywords: LITERAL_KEYWORDS,
	tokenizer: {
		root: [
			[/\d+#[0-9A-Fa-f_]+/, "number.hex"],
			[/[TtLl]?[Dd]?#[0-9A-Za-z_:.-]+/, "number.time"],
			[/\d+\.\d+([eE][-+]?\d+)?/, "number.float"],
			[/\d+/, "number"],
			[new RegExp(ST_STRING), "string"],
			[new RegExp(ST_WSTRING), "string"],
			[/[A-Za-z_][A-Za-z0-9_]*/, { cases: {
				"@typeKeywords": "type",
				"@operatorKeywords": "keyword.operator",
				"@literalKeywords": "constant.language",
				"@keywords": "keyword",
				"@default": "identifier"
			} }],
			[/%[IQM][XBWDL]?[0-9.]+/, "variable.parameter"],
			[
				/\(\*/,
				"comment",
				"@blockComment"
			],
			[/\/\/.*$/, "comment"],
			[/:=|=>|<>|<=|>=|[:=<>+\-*/]/, "operator"],
			[/[();,.]/, "delimiter"],
			[/\[|\]/, "delimiter.bracket"],
			[/[ \t\r\n]+/, "white"]
		],
		blockComment: [
			[/[^(*]+/, "comment"],
			[
				/\*\)/,
				"comment",
				"@pop"
			],
			[/[(*]/, "comment"]
		]
	}
};
/** IEC 61131-3's IL operators with their modifiers (N, C, CN) as matiec
* reads them. AND, OR, XOR, NOT and MOD are ST's operator words already. */
var IL_OPERATORS = [
	"LD",
	"LDN",
	"ST",
	"STN",
	"S",
	"R",
	"ANDN",
	"ORN",
	"XORN",
	"ADD",
	"SUB",
	"MUL",
	"DIV",
	"GT",
	"GE",
	"EQ",
	"NE",
	"LE",
	"LT",
	"JMP",
	"JMPC",
	"JMPCN",
	"CAL",
	"CALC",
	"CALCN",
	"RET",
	"RETC",
	"RETCN"
];
({ ...monarchLanguage }), [...OPERATOR_KEYWORDS, ...IL_OPERATORS];
//#endregion
//#region src/lib/editor/st-completions.ts
var STANDARD_FBS$1 = [
	"TON",
	"TOF",
	"TP",
	"CTU",
	"CTD",
	"CTUD",
	"R_TRIG",
	"F_TRIG",
	"RS",
	"SR"
];
var STANDARD_FNS = Object.keys({
	ABS: {
		params: [{
			name: "IN",
			type: "ANY_NUM"
		}],
		ret: "ANY_NUM"
	},
	SQRT: {
		params: [{
			name: "IN",
			type: "ANY_REAL"
		}],
		ret: "ANY_REAL"
	},
	LN: {
		params: [{
			name: "IN",
			type: "ANY_REAL"
		}],
		ret: "ANY_REAL"
	},
	LOG: {
		params: [{
			name: "IN",
			type: "ANY_REAL"
		}],
		ret: "ANY_REAL"
	},
	EXP: {
		params: [{
			name: "IN",
			type: "ANY_REAL"
		}],
		ret: "ANY_REAL"
	},
	SIN: {
		params: [{
			name: "IN",
			type: "ANY_REAL"
		}],
		ret: "ANY_REAL"
	},
	COS: {
		params: [{
			name: "IN",
			type: "ANY_REAL"
		}],
		ret: "ANY_REAL"
	},
	TAN: {
		params: [{
			name: "IN",
			type: "ANY_REAL"
		}],
		ret: "ANY_REAL"
	},
	MIN: {
		params: [{
			name: "IN1",
			type: "ANY_ELEMENTARY"
		}, {
			name: "IN2",
			type: "ANY_ELEMENTARY"
		}],
		ret: "ANY_ELEMENTARY",
		variadic: true
	},
	MAX: {
		params: [{
			name: "IN1",
			type: "ANY_ELEMENTARY"
		}, {
			name: "IN2",
			type: "ANY_ELEMENTARY"
		}],
		ret: "ANY_ELEMENTARY",
		variadic: true
	},
	LIMIT: {
		params: [
			{
				name: "MN",
				type: "ANY_ELEMENTARY"
			},
			{
				name: "IN",
				type: "ANY_ELEMENTARY"
			},
			{
				name: "MX",
				type: "ANY_ELEMENTARY"
			}
		],
		ret: "ANY_ELEMENTARY"
	},
	SEL: {
		params: [
			{
				name: "G",
				type: "BOOL"
			},
			{
				name: "IN0",
				type: "ANY"
			},
			{
				name: "IN1",
				type: "ANY"
			}
		],
		ret: "ANY"
	},
	MUX: {
		params: [
			{
				name: "K",
				type: "ANY_INT"
			},
			{
				name: "IN0",
				type: "ANY"
			},
			{
				name: "IN1",
				type: "ANY"
			}
		],
		ret: "ANY",
		variadic: true
	},
	SHL: {
		params: [{
			name: "IN",
			type: "ANY_BIT"
		}, {
			name: "N",
			type: "ANY_INT"
		}],
		ret: "ANY_BIT"
	},
	SHR: {
		params: [{
			name: "IN",
			type: "ANY_BIT"
		}, {
			name: "N",
			type: "ANY_INT"
		}],
		ret: "ANY_BIT"
	},
	ROL: {
		params: [{
			name: "IN",
			type: "ANY_BIT"
		}, {
			name: "N",
			type: "ANY_INT"
		}],
		ret: "ANY_BIT"
	},
	ROR: {
		params: [{
			name: "IN",
			type: "ANY_BIT"
		}, {
			name: "N",
			type: "ANY_INT"
		}],
		ret: "ANY_BIT"
	},
	LEN: {
		params: [{
			name: "IN",
			type: "ANY_STRING"
		}],
		ret: "INT"
	},
	LEFT: {
		params: [{
			name: "IN",
			type: "ANY_STRING"
		}, {
			name: "L",
			type: "ANY_INT"
		}],
		ret: "ANY_STRING"
	},
	RIGHT: {
		params: [{
			name: "IN",
			type: "ANY_STRING"
		}, {
			name: "L",
			type: "ANY_INT"
		}],
		ret: "ANY_STRING"
	},
	MID: {
		params: [
			{
				name: "IN",
				type: "ANY_STRING"
			},
			{
				name: "L",
				type: "ANY_INT"
			},
			{
				name: "P",
				type: "ANY_INT"
			}
		],
		ret: "ANY_STRING"
	},
	CONCAT: {
		params: [{
			name: "IN1",
			type: "ANY_STRING"
		}, {
			name: "IN2",
			type: "ANY_STRING"
		}],
		ret: "ANY_STRING",
		variadic: true
	},
	INSERT: {
		params: [
			{
				name: "IN1",
				type: "ANY_STRING"
			},
			{
				name: "IN2",
				type: "ANY_STRING"
			},
			{
				name: "P",
				type: "ANY_INT"
			}
		],
		ret: "ANY_STRING"
	},
	DELETE: {
		params: [
			{
				name: "IN",
				type: "ANY_STRING"
			},
			{
				name: "L",
				type: "ANY_INT"
			},
			{
				name: "P",
				type: "ANY_INT"
			}
		],
		ret: "ANY_STRING"
	},
	REPLACE: {
		params: [
			{
				name: "IN1",
				type: "ANY_STRING"
			},
			{
				name: "IN2",
				type: "ANY_STRING"
			},
			{
				name: "L",
				type: "ANY_INT"
			},
			{
				name: "P",
				type: "ANY_INT"
			}
		],
		ret: "ANY_STRING"
	},
	FIND: {
		params: [{
			name: "IN1",
			type: "ANY_STRING"
		}, {
			name: "IN2",
			type: "ANY_STRING"
		}],
		ret: "INT"
	}
});
/** Identifiers declared in the source's VAR* blocks - the local variables
* of the file. Heuristic (regex over VAR…END_VAR), which is fine: the
* result feeds Monaco's completion list, never a compiler. Handles
* `a, b, c : INT;` and `name AT %IX0.0 : BOOL;`. */
function localVars(text) {
	const names = /* @__PURE__ */ new Set();
	const blocks = text.match(/\bVAR\w*\b[\s\S]*?\bEND_VAR\b/gi) ?? [];
	for (const block of blocks) for (const m of block.matchAll(/([A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)*)\s*(?:AT\s+\S+\s*)?:(?!=)/g)) for (const n of m[1].split(",")) names.add(n.trim());
	for (const kw of [
		"VAR",
		"VAR_INPUT",
		"VAR_OUTPUT",
		"VAR_IN_OUT",
		"VAR_TEMP",
		"VAR_GLOBAL",
		"VAR_EXTERNAL",
		"RETAIN",
		"NON_RETAIN",
		"CONSTANT",
		"END_VAR"
	]) names.delete(kw);
	return [...names];
}
var POU_HEADER = /\b(FUNCTION_BLOCK|FUNCTION)\b\s+([A-Za-z_]\w*)\s*(?::\s*([A-Za-z_]\w*))?/gi;
/** Parameters declared in one class of VAR block (name + declared type) -
* the same name-list/`AT`/`:` shape localVars uses, scoped to that keyword's
* blocks and also capturing the type up to the `;`/`:=`/line end. The type is
* a display hint, so a coarse capture (e.g. `ARRAY[0..3] OF INT` verbatim) is
* fine. */
function varBlockParams(body, keyword) {
	const params = [];
	const blocks = body.match(new RegExp(`\\b${keyword}\\b[\\s\\S]*?\\bEND_VAR\\b`, "gi")) ?? [];
	for (const block of blocks) for (const m of block.matchAll(/([A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)*)\s*(?:AT\s+\S+\s*)?:(?!=)\s*([A-Za-z_][^;:\n]*?)\s*(?:;|:=|\n|$)/g)) {
		const type = m[2].trim().replace(/\s+/g, " ");
		for (const n of m[1].split(",")) {
			const name = n.trim();
			if (name.toUpperCase() !== keyword) params.push({
				name,
				type
			});
		}
	}
	return params;
}
/** VAR_INPUT parameters - the call-snippet source, and the FBD editor's
* input pins. */
function varInputParams(body) {
	return varBlockParams(body, "VAR_INPUT");
}
/** Extract every user-defined FUNCTION_BLOCK / FUNCTION across the project's
* textual POU files. Language-agnostic: POU declaration headers are shared
* IEC 61131-3 syntax, identical in Structured Text and Instruction List - so
* a .il file's function blocks are picked up too (they're referenceable from
* ST). The body between a header and its matching END_ keyword is scanned for
* VAR_INPUT params. Heuristic (regex, not a parser) - this feeds Monaco, never
* a compiler. */
function extractPous(files) {
	const pous = [];
	for (const f of files) {
		if (!/\.(st|iecst|il)$/i.test(f.name)) continue;
		const text = f.content;
		for (const m of text.matchAll(POU_HEADER)) {
			const kind = m[1].toUpperCase();
			const name = m[2];
			const returnType = kind === "FUNCTION" ? m[3] : void 0;
			const bodyStart = m.index + m[0].length;
			const end = new RegExp("\\bEND_" + kind + "\\b", "i").exec(text.slice(bodyStart));
			const body = end ? text.slice(bodyStart, bodyStart + end.index) : text.slice(bodyStart);
			pous.push({
				name,
				kind,
				returnType,
				inputs: varInputParams(body),
				outputs: varBlockParams(body, "VAR_OUTPUT"),
				file: f.name
			});
		}
	}
	return pous;
}
new Set([
	...keywords,
	...typeKeywords,
	...literalKeywords,
	...STANDARD_FBS$1,
	...STANDARD_FNS
].map((w) => w.toUpperCase()));
//#endregion
//#region src/lib/graphical/located-vars.ts
/** A declaration that names a hardware address: `lamp AT %QX0.0 : BOOL;`. */
var LOCATED = /\bAT\s+%/i;
/** matiec refuses a VAR block that mixes LOCATED and plain declarations:
*
*     VAR
*         lamp AT %QX0.0 : BOOL;
*         total : INT;          <- "invalid located variable declaration"
*     END_VAR
*
* The message points at a line of the CONCATENATED build source - a line
* the user never wrote - and it names the wrong variable, so it is exactly
* the class of error this project keeps replacing with one the diagram can
* explain. Found while verifying EN/ENO end to end: a function's
* destination is a plain variable, and a ladder POU very often has mapped
* I/O declared with AT, so that feature walks straight into it.
*
* Two VAR blocks are always legal, so both the fix and the advice are
* free. */
function blockMixesLocated(declarations) {
	for (const block of declarations.matchAll(/\bVAR\b[^]*?\bEND_VAR\b/gi)) {
		const lines = block[0].split("\n").slice(1, -1).filter((l) => /:/.test(l) && !/^\s*\(\*/.test(l));
		if (lines.some((l) => LOCATED.test(l)) && lines.some((l) => !LOCATED.test(l))) return true;
	}
	return false;
}
//#endregion
//#region src/lib/graphical/expression-names.ts
/** Words that look like identifiers and are not variables. */
var KEYWORDS = /* @__PURE__ */ new Set([
	"TRUE",
	"FALSE",
	"AND",
	"OR",
	"XOR",
	"NOT",
	"MOD",
	"NULL",
	"BOOL",
	"BYTE",
	"WORD",
	"DWORD",
	"INT",
	"UINT",
	"DINT",
	"UDINT",
	"SINT",
	"USINT",
	"REAL",
	"LREAL",
	"TIME",
	"DATE",
	"STRING"
]);
/** Everything that is not a name: comments, string literals, typed and
* based literals (`T#1s`, `16#FF`, `2#1010`), direct addresses (`%IX0.0`)
* and plain numbers. Blanked rather than removed so nothing accidentally
* joins up across a gap. */
function blankLiterals(text) {
	return text.replace(/\(\*[^]*?\*\)/g, " ").replace(new RegExp(`${ST_STRING}|${ST_WSTRING}`, "g"), " ").replace(/%[A-Za-z]*[0-9.]+/g, " ").replace(/[A-Za-z_]*#[0-9A-Fa-f_.:smhd]+/gi, " ").replace(/\b\d[\d_]*(\.\d[\d_]*)?([eE][+-]?\d+)?\b/g, " ");
}
/** The variable references in `text`, in order, without duplicates.
*
* A name directly followed by `(` is a CALL - `ABS(x)`, `SEL(g, a, b)`,
* or a user function - and calls are not variables: reporting `ABS` as
* undeclared would be a confident wrong diagnostic on perfectly good ST.
* Dotted paths come back whole (`onTime.Q`), because the first segment is
* what has to resolve. */
function expressionNames(text) {
	const cleaned = blankLiterals(text);
	const out = [];
	const seen = /* @__PURE__ */ new Set();
	for (const match of cleaned.matchAll(/[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)*/g)) {
		const name = match[0];
		if (KEYWORDS.has(name.toUpperCase())) continue;
		const after = cleaned.slice(match.index + name.length);
		if (/^\s*\(/.test(after)) continue;
		const key = name.toUpperCase();
		if (seen.has(key)) continue;
		seen.add(key);
		out.push(name);
	}
	return out;
}
/** True when the parentheses do not balance - the one syntax error worth
* catching here, because it is the one a person makes while typing and
* matiec reports somewhere else entirely. */
function unbalancedParens(text) {
	let depth = 0;
	for (const ch of blankLiterals(text)) if (ch === "(") depth++;
	else if (ch === ")" && --depth < 0) return true;
	return depth !== 0;
}
/** Does this text actually look like a TEST - something with an operator
* in it - rather than two names that lost the operator between them?
*
* Only ever a warning: `arr[2]` and `mixer.tank.level` are perfectly good
* operand text with no operator at all, so the check is narrow on
* purpose - text that contains a SPACE but nothing that could be an
* operator is the shape of a typo and almost nothing else. */
function looksUnfinished(text) {
	const raw = text.trim();
	if (!/\s/.test(raw)) return false;
	if (/[=<>+\-*/&|(),[\]]/.test(raw)) return false;
	return !/\b(AND|OR|XOR|NOT|MOD)\b/i.test(raw);
}
/** The direct addresses (`%IX0.0`, `%QW2`, `%MD4`) this text uses, outside
* comments and strings, without duplicates.
*
* In a declaration, `lamp AT %QX0.0 : BOOL;` is how a name meets the
* hardware. In a body - a contact, an input node, a transition - IEC
* 61131-3 has deprecated them since its 3rd edition (2013, Annex B: "Use
* of directly represented variables in the body of POUs and methods").
* matiec still accepts them, so this feeds a warning, never an error. */
function directAddresses(text) {
	const cleaned = text.replace(/\(\*[^]*?\*\)/g, " ").replace(new RegExp(`${ST_STRING}|${ST_WSTRING}`, "g"), " ");
	const out = [];
	const seen = /* @__PURE__ */ new Set();
	for (const match of cleaned.matchAll(/%[IQM][XBWDL]?\d+(?:\.\d+)*/gi)) {
		const key = match[0].toUpperCase();
		if (seen.has(key)) continue;
		seen.add(key);
		out.push(match[0]);
	}
	return out;
}
/** The warning for one direct address in a POU body: why, and the fix. */
function directAddressWarning(where, address) {
	return `${where} uses the direct address ${address} - IEC 61131-3 deprecates direct addresses in a program body since its 3rd edition. Map the channel and use its name, or declare a variable AT ${address} and use that`;
}
//#endregion
//#region src/lib/graphical/sfc-model.ts
/** File extension for SFC chart documents. */
var SFC_EXTENSION = ".sfc";
function isSfcFileName(name) {
	return name.toLowerCase().endsWith(SFC_EXTENSION);
}
var SFC_QUALIFIERS = [
	"N",
	"S",
	"R",
	"P",
	"P0",
	"P1",
	"L",
	"D",
	"SD",
	"DS",
	"SL"
];
/** Qualifiers that require an accompanying time (IEC action_qualifier grammar). */
var TIMED_QUALIFIERS = /* @__PURE__ */ new Set([
	"L",
	"D",
	"SD",
	"DS",
	"SL"
]);
var SfcDocError = class extends Error {};
var IDENTIFIER_RE = /^[A-Za-z](?:[A-Za-z0-9]|_(?=[A-Za-z0-9]))*$/;
var RESERVED_WORDS = new Set([
	"PROGRAM",
	"END_PROGRAM",
	"FUNCTION",
	"END_FUNCTION",
	"FUNCTION_BLOCK",
	"END_FUNCTION_BLOCK",
	"CONFIGURATION",
	"END_CONFIGURATION",
	"RESOURCE",
	"END_RESOURCE",
	"TASK",
	"WITH",
	"ON",
	"SINGLE",
	"INTERVAL",
	"PRIORITY",
	"VAR",
	"VAR_INPUT",
	"VAR_OUTPUT",
	"VAR_IN_OUT",
	"VAR_TEMP",
	"VAR_GLOBAL",
	"VAR_EXTERNAL",
	"VAR_ACCESS",
	"VAR_CONFIG",
	"END_VAR",
	"TYPE",
	"END_TYPE",
	"STRUCT",
	"END_STRUCT",
	"ARRAY",
	"OF",
	"AT",
	"RETAIN",
	"NON_RETAIN",
	"CONSTANT",
	"READ_ONLY",
	"READ_WRITE",
	"STEP",
	"END_STEP",
	"INITIAL_STEP",
	"TRANSITION",
	"END_TRANSITION",
	"FROM",
	"TO",
	"ACTION",
	"END_ACTION",
	"IF",
	"THEN",
	"ELSIF",
	"ELSE",
	"END_IF",
	"CASE",
	"END_CASE",
	"FOR",
	"BY",
	"DO",
	"END_FOR",
	"WHILE",
	"END_WHILE",
	"REPEAT",
	"UNTIL",
	"END_REPEAT",
	"EXIT",
	"RETURN",
	"AND",
	"OR",
	"XOR",
	"NOT",
	"MOD",
	"TRUE",
	"FALSE",
	"BOOL",
	"SINT",
	"INT",
	"DINT",
	"LINT",
	"USINT",
	"UINT",
	"UDINT",
	"ULINT",
	"REAL",
	"LREAL",
	"TIME",
	"DATE",
	"TIME_OF_DAY",
	"TOD",
	"DATE_AND_TIME",
	"DT",
	"STRING",
	"WSTRING",
	"BYTE",
	"WORD",
	"DWORD",
	"LWORD"
].map((w) => w.toUpperCase()));
/** IEC is case-insensitive, so `on`, `On` and `ON` are one keyword. */
function isReservedIecWord(name) {
	return RESERVED_WORDS.has(name.trim().toUpperCase());
}
function isValidIecIdentifier(name) {
	return IDENTIFIER_RE.test(name) && !isReservedIecWord(name);
}
/** A TYPE name - identifier-SHAPED, with no reserved-word check, because
* most type names ARE reserved words (`INT`, `BOOL`, `TIME`). The
* reserved-word rule guards names the user invents; a type is a name the
* language already owns. */
function isValidIecTypeName(name) {
	return IDENTIFIER_RE.test(name.trim());
}
/** Why a name was refused, phrased to follow the name in a message:
* `"On" is a reserved IEC word…`. One wording, so the rename dialogs and
* the Problems tab say the same thing. */
function identifierProblem(name) {
	return isReservedIecWord(name) ? "is a reserved IEC word - the compiler cannot use it as a name" : "is not a valid IEC identifier";
}
var DURATION_RE = /^(?:T|TIME)#[0-9dhmsu_.]+$/i;
function isValidIecDuration(text) {
	return DURATION_RE.test(text);
}
function fail$2(msg) {
	throw new SfcDocError(msg);
}
function asString$1(v, where) {
	if (typeof v !== "string") fail$2(`${where} must be a string`);
	return v;
}
function asInt$1(v, where) {
	if (typeof v !== "number" || !Number.isInteger(v)) fail$2(`${where} must be an integer`);
	return v;
}
function asArray$2(v, where) {
	if (!Array.isArray(v)) fail$2(`${where} must be an array`);
	return v;
}
function asObject$2(v, where) {
	if (typeof v !== "object" || v === null || Array.isArray(v)) fail$2(`${where} must be an object`);
	return v;
}
function parseAssociation(v, where) {
	const obj = asObject$2(v, where);
	const qualifier = asString$1(obj.qualifier, `${where}.qualifier`);
	if (!SFC_QUALIFIERS.includes(qualifier)) fail$2(`${where}.qualifier must be one of ${SFC_QUALIFIERS.join(", ")}`);
	const out = {
		action: asString$1(obj.action, `${where}.action`),
		qualifier
	};
	if (obj.time !== void 0) out.time = asString$1(obj.time, `${where}.time`);
	return out;
}
function parseStep(v, where) {
	const obj = asObject$2(v, where);
	if (typeof obj.initial !== "boolean") fail$2(`${where}.initial must be a boolean`);
	return {
		name: asString$1(obj.name, `${where}.name`),
		initial: obj.initial,
		associations: asArray$2(obj.associations ?? [], `${where}.associations`).map((a, i) => parseAssociation(a, `${where}.associations[${i}]`)),
		x: asInt$1(obj.x ?? 0, `${where}.x`),
		y: asInt$1(obj.y ?? 0, `${where}.y`)
	};
}
function parseTransition(v, where) {
	const obj = asObject$2(v, where);
	return {
		from: asArray$2(obj.from, `${where}.from`).map((s, i) => asString$1(s, `${where}.from[${i}]`)),
		to: asArray$2(obj.to, `${where}.to`).map((s, i) => asString$1(s, `${where}.to[${i}]`)),
		condition: asString$1(obj.condition, `${where}.condition`),
		priority: obj.priority === void 0 || obj.priority === null ? null : asInt$1(obj.priority, `${where}.priority`)
	};
}
/** Parse a `.sfc` file's content. Throws SfcDocError with a message fit for
* the UI when the content is not a structurally valid SFC document. */
function parseSfcDocument(content) {
	let raw;
	try {
		raw = JSON.parse(content);
	} catch (e) {
		fail$2(`not valid JSON: ${e instanceof Error ? e.message : String(e)}`);
	}
	const obj = asObject$2(raw, "document");
	if (obj.kind !== "sfc") fail$2(`document kind is ${JSON.stringify(obj.kind)}, expected "sfc"`);
	if (obj.version !== 0) fail$2(`unsupported sfc document version ${JSON.stringify(obj.version)}`);
	const pouType = obj.pouType ?? "program";
	if (pouType !== "program" && pouType !== "function_block") fail$2(`pouType must be "program" or "function_block"`);
	return {
		kind: "sfc",
		version: 0,
		pou: asString$1(obj.pou, "pou"),
		pouType,
		declarations: asString$1(obj.declarations ?? "", "declarations"),
		steps: asArray$2(obj.steps ?? [], "steps").map((s, i) => parseStep(s, `steps[${i}]`)),
		transitions: asArray$2(obj.transitions ?? [], "transitions").map((t, i) => parseTransition(t, `transitions[${i}]`)),
		actions: asArray$2(obj.actions ?? [], "actions").map((a, i) => {
			const obj2 = asObject$2(a, `actions[${i}]`);
			return {
				name: asString$1(obj2.name, `actions[${i}].name`),
				body: asString$1(obj2.body, `actions[${i}].body`)
			};
		})
	};
}
function err$1(message) {
	return {
		severity: "error",
		message
	};
}
function warn$1(message) {
	return {
		severity: "warning",
		message
	};
}
/** IEC identifiers are case-insensitive - uniqueness and references compare
* folded. */
var fold$1 = (s) => s.toUpperCase();
/** Does the chart mention a mapped I/O tag anywhere the build will see it -
* an action body or a transition condition? Word-boundary matched, the
* same way wasmplc-toolchain/wasmplc-build/src/project_io.rs decides which POUs get a VAR_EXTERNAL. */
function referencesIoTag(doc, ioTags) {
	const text = [...doc.actions.map((a) => a.body), ...doc.transitions.map((t) => t.condition)].join("\n");
	for (const tag of ioTags) {
		const name = tag.trim();
		if (name && new RegExp(`\\b${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`, "i").test(text)) return true;
	}
	return false;
}
/** `ioTags` is the project's mapped I/O symbol names (io-map-parse's
* `ioSymbolNames`): a chart whose actions only drive mapped channels needs
* no VAR block of its own, because the build splices the matching
* VAR_EXTERNAL in (spec/io-tags.md). Absent, the check falls back to what
* the chart itself declares. */
function validateSfcDocument(doc, ioTags = []) {
	const out = [];
	if (!isValidIecIdentifier(doc.pou)) out.push(err$1(`POU name ${JSON.stringify(doc.pou)} ${identifierProblem(doc.pou)}`));
	if (!doc.declarations.trim() && !referencesIoTag(doc, ioTags)) out.push(err$1("chart has no variable declarations - matiec requires at least one VAR/VAR_EXTERNAL block declaring a variable. Declare one, or reference a mapped I/O tag or a global variable (the build declares those for you)."));
	if (blockMixesLocated(doc.declarations)) out.push(err$1("a VAR block mixes located declarations (AT %IX0.0) with plain ones - matiec refuses that. Put the plain declarations in their own VAR ... END_VAR block."));
	{
		const clash = localVars(doc.declarations).find((v) => v.toUpperCase() === doc.pou.trim().toUpperCase());
		if (clash) out.push(err$1(`${JSON.stringify(clash)} is also the name of this POU - matiec refuses that. Rename one of them.`));
	}
	const stepNames = /* @__PURE__ */ new Map();
	for (const s of doc.steps) {
		if (!isValidIecIdentifier(s.name)) {
			out.push(err$1(`step name ${JSON.stringify(s.name)} ${identifierProblem(s.name)}`));
			continue;
		}
		if (stepNames.has(fold$1(s.name))) out.push(err$1(`duplicate step name "${s.name}"`));
		else stepNames.set(fold$1(s.name), s.name);
	}
	const actionNames = /* @__PURE__ */ new Map();
	for (const a of doc.actions) {
		if (!isValidIecIdentifier(a.name)) {
			out.push(err$1(`action name ${JSON.stringify(a.name)} ${identifierProblem(a.name)}`));
			continue;
		}
		if (actionNames.has(fold$1(a.name))) out.push(err$1(`duplicate action name "${a.name}"`));
		else actionNames.set(fold$1(a.name), a.name);
		if (stepNames.has(fold$1(a.name))) out.push(err$1(`"${a.name}" is both a step and an action - they share the POU namespace`));
		if (!a.body.trim()) out.push(err$1(`action "${a.name}" has an empty body - add at least one ST statement`));
	}
	{
		const vars = new Map(localVars(doc.declarations).map((v) => [fold$1(v), v]));
		const named = [...doc.steps.map((s) => ["step", s.name]), ...doc.actions.map((a) => ["action", a.name])];
		for (const [what, name] of named) {
			const v = vars.get(fold$1(name));
			if (v) out.push(err$1(`${what} "${name}" has the name of the variable "${v}" - IEC 61131-3 names ignore case, so they are one name. Rename one of them.`));
		}
	}
	const initial = doc.steps.filter((s) => s.initial);
	if (doc.steps.length === 0) out.push(err$1("chart has no steps"));
	else if (initial.length === 0) out.push(err$1("chart has no initial step"));
	else if (initial.length > 1) out.push(err$1(`chart has ${initial.length} initial steps (${initial.map((s) => s.name).join(", ")}) - exactly one is required`));
	for (const s of doc.steps) for (const assoc of s.associations) {
		const where = `step "${s.name}" action "${assoc.action}"`;
		if (!isValidIecIdentifier(assoc.action)) out.push(err$1(`${where}: ${identifierProblem(assoc.action).replace(/^is /, "")}`));
		if (TIMED_QUALIFIERS.has(assoc.qualifier)) {
			if (!assoc.time) out.push(err$1(`${where}: qualifier ${assoc.qualifier} requires a time`));
			else if (!isValidIecDuration(assoc.time)) out.push(err$1(`${where}: time ${JSON.stringify(assoc.time)} is not an IEC duration (e.g. T#2s)`));
		} else if (assoc.time !== void 0) out.push(err$1(`${where}: qualifier ${assoc.qualifier} takes no time`));
	}
	doc.transitions.forEach((t, i) => {
		const where = `transition ${i + 1} (${t.from.join(",") || "?"} → ${t.to.join(",") || "?"})`;
		if (t.from.length === 0) out.push(err$1(`${where}: no source step`));
		if (t.to.length === 0) out.push(err$1(`${where}: no target step`));
		for (const name of [...t.from, ...t.to]) if (!stepNames.has(fold$1(name))) out.push(err$1(`${where}: references unknown step "${name}"`));
		if (!t.condition.trim()) out.push(err$1(`${where}: empty condition`));
		if (t.priority !== null && t.priority < 0) out.push(err$1(`${where}: priority must be >= 0`));
		for (const address of directAddresses(t.condition)) out.push(warn$1(directAddressWarning(where, address)));
	});
	for (const a of doc.actions) for (const address of directAddresses(a.body)) out.push(warn$1(directAddressWarning(`action "${a.name}"`, address)));
	if (initial.length === 1 && out.every((d) => d.severity !== "error")) {
		const reached = /* @__PURE__ */ new Set([fold$1(initial[0].name)]);
		let grew = true;
		while (grew) {
			grew = false;
			for (const t of doc.transitions) if (t.from.every((f) => reached.has(fold$1(f)))) {
				for (const target of t.to) if (!reached.has(fold$1(target))) {
					reached.add(fold$1(target));
					grew = true;
				}
			}
		}
		for (const s of doc.steps) if (!reached.has(fold$1(s.name))) out.push(warn$1(`step "${s.name}" is unreachable from the initial step`));
	}
	return out;
}
//#endregion
//#region src/lib/graphical/fbd-graph.ts
/** Spatial order: top-to-bottom, then left-to-right, with the id as a final
* tie-break so the result never depends on array order (two nodes in one
* cell is a drawing the editor shouldn't allow, but generation must still
* be deterministic). */
function spatially(a, b) {
	return a.y - b.y || a.x - b.x || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}
function index(doc) {
	return new Map(doc.nodes.map((n) => [n.id, n]));
}
function isFbCall(node, catalog) {
	return node?.kind === "block" && lookupBlock(catalog, node.type)?.class === "fb";
}
/** Every ref a node reads from. A rung element reads a LIST (its parallel
* branches); an FBD pin reads one; a rail and an in-variable read none. */
function refsOf(node) {
	if (node.kind === "out") return node.source ? [node.source] : [];
	if (node.kind === "block") return node.inputs.flatMap((i) => i.source ? [i.source] : []);
	if (node.kind === "contact" || node.kind === "coil") return node.sources;
	return [];
}
/** The statements the generator will emit: every FB call (a block with
* state runs whether or not anyone reads it - a TON nobody watches still
* has to tick) and every assignment, whether written as an FBD output
* variable or a ladder coil. */
function fbdSinks(doc, catalog) {
	return doc.nodes.filter((n) => n.kind === "out" || n.kind === "coil" || isFbCall(n, catalog)).map((n) => ({
		id: n.id,
		x: n.x,
		y: n.y
	})).sort(spatially);
}
/** Combinational loops - cycles that never pass through a function block,
* so there is no state to hold last scan's value and the expression would
* be infinite. Returned as node-id paths, first node repeated implicitly. */
function fbdCycles(doc, catalog) {
	const nodes = index(doc);
	const cycles = [];
	const state = /* @__PURE__ */ new Map();
	const stack = [];
	const walk = (id) => {
		const node = nodes.get(id);
		if (!node || isFbCall(node, catalog)) return;
		const seen = state.get(id);
		if (seen === "done") return;
		if (seen === "open") {
			const from = stack.indexOf(id);
			if (from !== -1) cycles.push(stack.slice(from));
			return;
		}
		state.set(id, "open");
		stack.push(id);
		for (const ref of refsOf(node)) walk(ref.node);
		stack.pop();
		state.set(id, "done");
	};
	for (const sink of fbdSinks(doc, catalog)) {
		const node = nodes.get(sink.id);
		if (!node) continue;
		for (const ref of refsOf(node)) walk(ref.node);
	}
	return cycles;
}
/** Which FB calls a sink's inputs depend on: walk back through the value
* graph, stop at function blocks (their value is `inst.PIN`, which needs
* the call to have happened). */
function dependencies(start, nodes, catalog) {
	const deps = /* @__PURE__ */ new Set();
	const seen = /* @__PURE__ */ new Set([start.id]);
	const queue = refsOf(start).map((r) => r.node);
	while (queue.length > 0) {
		const id = queue.pop();
		if (seen.has(id)) continue;
		seen.add(id);
		const node = nodes.get(id);
		if (!node) continue;
		if (isFbCall(node, catalog)) {
			deps.add(id);
			continue;
		}
		for (const ref of refsOf(node)) queue.push(ref.node);
	}
	return deps;
}
/** Order the statements. Kahn's algorithm, but the ready set is drained in
* SPATIAL order rather than insertion order - that is what makes the
* generated ST read like the diagram. */
function orderFbdSinks(doc, catalog) {
	const nodes = index(doc);
	const sinks = fbdSinks(doc, catalog);
	const sinkIds = new Set(sinks.map((s) => s.id));
	const deps = /* @__PURE__ */ new Map();
	for (const sink of sinks) {
		const node = nodes.get(sink.id);
		deps.set(sink.id, node ? new Set([...dependencies(node, nodes, catalog)].filter((d) => sinkIds.has(d))) : /* @__PURE__ */ new Set());
	}
	const order = [];
	const feedback = [];
	const emitted = /* @__PURE__ */ new Set();
	const remaining = [...sinks];
	while (remaining.length > 0) {
		const readyIndex = remaining.findIndex((s) => [...deps.get(s.id) ?? []].every((d) => emitted.has(d)));
		if (readyIndex !== -1) {
			const [next] = remaining.splice(readyIndex, 1);
			order.push(next.id);
			emitted.add(next.id);
			continue;
		}
		const [next] = remaining.splice(0, 1);
		for (const d of deps.get(next.id) ?? []) if (!emitted.has(d)) feedback.push({
			reader: next.id,
			writer: d
		});
		order.push(next.id);
		emitted.add(next.id);
	}
	return {
		order,
		feedback,
		observableTies: observableTies(doc, catalog, order)
	};
}
/** Ties whose ORDER a user could observe: two assignments to one variable,
* or two calls to one FB instance. Independent networks are otherwise
* order-insensitive by construction, which is what makes pure spatial
* ordering safe to ship (§9.5). */
function observableTies(doc, catalog, order) {
	const nodes = index(doc);
	const rank = new Map(order.map((id, i) => [id, i]));
	const byTarget = /* @__PURE__ */ new Map();
	for (const id of order) {
		const node = nodes.get(id);
		if (!node) continue;
		const key = node.kind === "out" ? `variable ${JSON.stringify(node.expression.trim())}` : node.kind === "coil" ? `variable ${JSON.stringify(node.variable.trim())}` : node.kind === "block" && node.instance ? `instance ${JSON.stringify(node.instance)}` : null;
		if (key === null) continue;
		byTarget.set(key, [...byTarget.get(key) ?? [], id]);
	}
	const out = [];
	for (const [what, ids] of byTarget) {
		if (ids.length < 2) continue;
		out.push({
			what,
			sinks: [...ids].sort((a, b) => (rank.get(a) ?? 0) - (rank.get(b) ?? 0))
		});
	}
	return out;
}
/** Diagnostics that need the graph rather than the document: the
* feedback-loop notices and the observable ties. Combinational cycles are
* errors and live in validateFbdDocument via fbdCycles. */
function fbdGraphWarnings(doc, catalog) {
	const nodes = index(doc);
	const label = (id) => {
		const n = nodes.get(id);
		return n ? nodeLabel(n) : id;
	};
	const { feedback, observableTies: ties } = orderFbdSinks(doc, catalog);
	const out = [];
	for (const f of feedback) out.push({
		message: `feedback loop: ${label(f.reader)} reads ${label(f.writer)}, which runs later in the scan - so it sees last scan's value`,
		node: f.reader
	});
	for (const tie of ties) out.push({
		message: `${tie.sinks.length} networks write the same ${tie.what} - executing top-to-bottom, left-to-right as drawn`,
		node: tie.sinks[0]
	});
	return out;
}
/** The POU keyword for a kind. Both generators emit their POU with this,
* so a document cannot open one keyword and close another. */
function pouKeyword(pouType) {
	if (pouType === "function_block") return "FUNCTION_BLOCK";
	if (pouType === "function") return "FUNCTION";
	return "PROGRAM";
}
/** The POU's first line. A FUNCTION carries its return type there
* (`FUNCTION Doubled : INT`) - that IS its output, so it is part of the
* declaration rather than of the body. */
function pouHeader(doc) {
	const keyword = pouKeyword(doc.pouType);
	if (doc.pouType !== "function") return `${keyword} ${doc.pou}`;
	return `${keyword} ${doc.pou} : ${(doc.returnType || "BOOL").trim()}`;
}
/** The document's declaration as ST: header, the user's own VAR blocks,
* closing keyword - and no body. Not build output; nothing compiles this.
* It exists to be READ (by extractPous), which is why an empty or
* half-written declaration block is fine here and reported elsewhere. */
function pouDeclarationSt(doc) {
	const keyword = pouKeyword(doc.pouType);
	const decls = doc.declarations.trim();
	return [
		pouHeader(doc),
		...decls ? [decls] : [],
		`END_${keyword}`
	].join("\n") + "\n";
}
//#endregion
//#region src/lib/graphical/fbd-model.ts
var FBD_EXTENSION = ".fbd";
function isFbdFileName(name) {
	return name.toLowerCase().endsWith(FBD_EXTENSION);
}
function isLdFileName(name) {
	return name.toLowerCase().endsWith(".ld");
}
/** A function or operator wired into a rung: the rung drives EN, so the
* call is gated and the result is stored rather than inlined. False for a
* plain FBD operator (no EN pin) and for every function block. */
function isEnabledFunction(node, catalog) {
	if (node.kind !== "block") return false;
	const spec = lookupBlock(catalog, node.type);
	return !!spec && spec.class !== "fb" && node.inputs.some((i) => i.pin === "EN");
}
/** The `out` node that stores an enabled function's result, if it has one.
* A destination is data, not rung path: the layout draws it ON the box and
* the generator gates its assignment. */
function destinationOf(doc, blockId) {
	return doc.nodes.find((n) => n.kind === "out" && n.source?.node === blockId && n.source?.pin === void 0) ?? null;
}
var FbdDocError = class extends Error {};
/** IEC operators, as the FIRST-RELEASE floor agreed in §9.6: boolean
* logic, arithmetic, comparison, selection, and the common conversions.
* All of them are also legal FUNCTION CALLS in ST - verified against real
* matiec, which is what lets the generator emit one uniform call syntax and
* never reason about operator precedence (a whole class of "device
* motion" bugs that simply cannot occur if no expression is ever built by
* concatenation). */
var OPERATORS = {
	AND: {
		pins: ["IN1", "IN2"],
		extensible: true
	},
	OR: {
		pins: ["IN1", "IN2"],
		extensible: true
	},
	XOR: {
		pins: ["IN1", "IN2"],
		extensible: true
	},
	NOT: { pins: ["IN1"] },
	ADD: {
		pins: ["IN1", "IN2"],
		extensible: true
	},
	SUB: { pins: ["IN1", "IN2"] },
	MUL: {
		pins: ["IN1", "IN2"],
		extensible: true
	},
	DIV: { pins: ["IN1", "IN2"] },
	MOD: { pins: ["IN1", "IN2"] },
	ABS: { pins: ["IN1"] },
	GT: { pins: ["IN1", "IN2"] },
	GE: { pins: ["IN1", "IN2"] },
	EQ: { pins: ["IN1", "IN2"] },
	NE: { pins: ["IN1", "IN2"] },
	LE: { pins: ["IN1", "IN2"] },
	LT: { pins: ["IN1", "IN2"] },
	SEL: { pins: [
		"G",
		"IN0",
		"IN1"
	] },
	MUX: {
		pins: [
			"K",
			"IN0",
			"IN1"
		],
		extensible: true
	},
	MIN: {
		pins: ["IN1", "IN2"],
		extensible: true
	},
	MAX: {
		pins: ["IN1", "IN2"],
		extensible: true
	},
	LIMIT: { pins: [
		"MN",
		"IN",
		"MX"
	] },
	MOVE: { pins: ["IN1"] }
};
var CONVERSIONS = [
	"BOOL_TO_INT",
	"BOOL_TO_DINT",
	"BOOL_TO_REAL",
	"INT_TO_BOOL",
	"INT_TO_DINT",
	"INT_TO_REAL",
	"INT_TO_TIME",
	"DINT_TO_INT",
	"DINT_TO_REAL",
	"DINT_TO_BOOL",
	"REAL_TO_INT",
	"REAL_TO_DINT",
	"REAL_TO_BOOL",
	"TIME_TO_DINT",
	"TIME_TO_INT"
];
/** Standard function blocks - the same port data the ST completions use
* (STANDARD_FB_INPUTS), so the palette and the generator can never drift
* apart. Outputs are here for DRAWING only (see FbdBlockSpec.outputs) -
* validation never rejects a pin name on their basis, because matiec is
* the authority on whether `t1.Q` exists. */
var STANDARD_FBS = {
	TON: {
		pins: ["IN", "PT"],
		outputs: ["Q", "ET"]
	},
	TOF: {
		pins: ["IN", "PT"],
		outputs: ["Q", "ET"]
	},
	TP: {
		pins: ["IN", "PT"],
		outputs: ["Q", "ET"]
	},
	CTU: {
		pins: [
			"CU",
			"R",
			"PV"
		],
		outputs: ["Q", "CV"]
	},
	CTD: {
		pins: [
			"CD",
			"LD",
			"PV"
		],
		outputs: ["Q", "CV"]
	},
	CTUD: {
		pins: [
			"CU",
			"CD",
			"R",
			"LD",
			"PV"
		],
		outputs: [
			"QU",
			"QD",
			"CV"
		]
	},
	R_TRIG: {
		pins: ["CLK"],
		outputs: ["Q"]
	},
	F_TRIG: {
		pins: ["CLK"],
		outputs: ["Q"]
	},
	RS: {
		pins: ["S", "R1"],
		outputs: ["Q1"]
	},
	SR: {
		pins: ["S1", "R"],
		outputs: ["Q1"]
	}
};
/** The built-in half of the catalog: everything that exists without the
* user writing any code. */
function builtinFbdCatalog() {
	const cat = /* @__PURE__ */ new Map();
	for (const [name, spec] of Object.entries(OPERATORS)) cat.set(name, {
		class: "operator",
		pins: spec.pins,
		outputs: [],
		extensible: spec.extensible
	});
	for (const name of CONVERSIONS) cat.set(name, {
		class: "operator",
		pins: ["IN1"],
		outputs: []
	});
	for (const [name, spec] of Object.entries(STANDARD_FBS)) cat.set(name, {
		class: "fb",
		pins: spec.pins,
		outputs: spec.outputs
	});
	return cat;
}
/** Add the project's own POUs. A FUNCTION_BLOCK becomes a callable block
* with state; a FUNCTION becomes an evaluated one. Multi-output functions
* are out of first-release scope (§9.6), so every user FUNCTION is treated
* as single-output - which is what its return value is. */
function extendFbdCatalog(cat, pous) {
	for (const pou of pous) {
		const cls = pou.kind.toUpperCase() === "FUNCTION_BLOCK" ? "fb" : "function";
		cat.set(pou.name.toUpperCase(), {
			class: cls,
			pins: pou.inputs.map((p) => p.name),
			outputs: cls === "fb" ? (pou.outputs ?? []).map((p) => p.name) : []
		});
	}
	return cat;
}
function lookupBlock(cat, type) {
	return cat.get(type.toUpperCase());
}
function fail$1(msg) {
	throw new FbdDocError(msg);
}
function asString(v, where) {
	if (typeof v !== "string") fail$1(`${where} must be a string`);
	return v;
}
function asInt(v, where) {
	if (typeof v !== "number" || !Number.isInteger(v)) fail$1(`${where} must be an integer`);
	return v;
}
function asArray$1(v, where) {
	if (!Array.isArray(v)) fail$1(`${where} must be an array`);
	return v;
}
function asObject$1(v, where) {
	if (typeof v !== "object" || v === null || Array.isArray(v)) fail$1(`${where} must be an object`);
	return v;
}
function parseRef(v, where) {
	if (v === null || v === void 0) return null;
	const obj = asObject$1(v, where);
	const ref = { node: asString(obj.node, `${where}.node`) };
	if (obj.pin !== void 0 && obj.pin !== null) ref.pin = asString(obj.pin, `${where}.pin`);
	return ref;
}
function parseNode(v, where) {
	const obj = asObject$1(v, where);
	const id = asString(obj.id, `${where}.id`);
	const x = asInt(obj.x ?? 0, `${where}.x`);
	const y = asInt(obj.y ?? 0, `${where}.y`);
	const kind = obj.kind;
	if (kind === "in") return {
		id,
		kind,
		x,
		y,
		expression: asString(obj.expression, `${where}.expression`)
	};
	if (kind === "out") return {
		id,
		kind,
		x,
		y,
		expression: asString(obj.expression, `${where}.expression`),
		source: parseRef(obj.source, `${where}.source`)
	};
	if (kind === "rail") return {
		id,
		kind,
		x,
		y
	};
	if (kind === "contact" || kind === "coil") {
		const modifiers = kind === "contact" ? [
			"none",
			"negated",
			"rising",
			"falling"
		] : [
			"none",
			"negated",
			"set",
			"reset"
		];
		const modifier = asString(obj.modifier ?? "none", `${where}.modifier`);
		if (!modifiers.includes(modifier)) fail$1(`${where}.modifier must be one of ${modifiers.join(", ")}`);
		return {
			id,
			kind,
			x,
			y,
			variable: asString(obj.variable, `${where}.variable`),
			modifier,
			sources: asArray$1(obj.sources ?? [], `${where}.sources`).map((r, i) => parseRef(r, `${where}.sources[${i}]`)).filter((r) => r !== null)
		};
	}
	if (kind === "block") return {
		id,
		kind,
		x,
		y,
		type: asString(obj.type, `${where}.type`),
		instance: obj.instance === void 0 || obj.instance === null ? null : asString(obj.instance, `${where}.instance`),
		inputs: asArray$1(obj.inputs ?? [], `${where}.inputs`).map((p, i) => {
			const po = asObject$1(p, `${where}.inputs[${i}]`);
			return {
				pin: asString(po.pin, `${where}.inputs[${i}].pin`),
				source: parseRef(po.source, `${where}.inputs[${i}].source`)
			};
		})
	};
	return fail$1(`${where}.kind must be "in", "out", "block", "rail", "contact" or "coil"`);
}
function parseFbdDocument(content) {
	let raw;
	try {
		raw = JSON.parse(content);
	} catch (e) {
		fail$1(`not valid JSON: ${e instanceof Error ? e.message : String(e)}`);
	}
	const obj = asObject$1(raw, "document");
	if (obj.kind !== "fbd" && obj.kind !== "ld") fail$1(`document kind is ${JSON.stringify(obj.kind)}, expected "fbd" or "ld"`);
	if (obj.version !== 0) fail$1(`unsupported fbd document version ${JSON.stringify(obj.version)}`);
	const pouType = obj.pouType ?? "program";
	if (pouType !== "program" && pouType !== "function_block" && pouType !== "function") fail$1("pouType must be \"program\", \"function_block\" or \"function\"");
	const returnType = obj.returnType === void 0 ? void 0 : asString(obj.returnType, "returnType");
	if (pouType === "function" && returnType !== void 0 && !isValidIecTypeName(returnType)) fail$1(`returnType ${JSON.stringify(returnType)} is not a type name`);
	return {
		kind: obj.kind,
		version: 0,
		pou: asString(obj.pou, "pou"),
		pouType,
		...pouType === "function" ? { returnType: returnType ?? "BOOL" } : {},
		declarations: asString(obj.declarations ?? "", "declarations"),
		nodes: asArray$1(obj.nodes ?? [], "nodes").map((n, i) => parseNode(n, `nodes[${i}]`))
	};
}
function err(message, node) {
	return node === void 0 ? {
		severity: "error",
		message
	} : {
		severity: "error",
		message,
		node
	};
}
function warn(message, node) {
	return node === void 0 ? {
		severity: "warning",
		message
	} : {
		severity: "warning",
		message,
		node
	};
}
/** A variable REFERENCE: `lamp`, `onTime.Q`, `mixer.tank.level` - every
* dot-separated segment a legal IEC identifier (so reserved words are out
* too, since isValidIecIdentifier refuses them). What a contact tests and
* what a coil or an output node assigns to must be one of these; an input
* node may be a literal or an expression, and is not checked. */
function isVariableReference(text) {
	const trimmed = text.trim();
	if (trimmed === "") return false;
	return trimmed.split(".").every((segment) => isValidIecIdentifier(segment));
}
/** Why a name was refused, phrased to follow it in a message. Names the
* ACTUAL fault where it can - a space and a reserved word are different
* mistakes and lead to different fixes. */
function nameProblem(text) {
	const trimmed = text.trim();
	if (/\s/.test(trimmed)) return "is not a variable name - it contains a space";
	const reserved = trimmed.split(".").find((segment) => isReservedIecWord(segment));
	if (reserved) return `is not usable - "${reserved}" is a reserved IEC word`;
	return "is not a valid variable name";
}
/** Every name this document may legitimately refer to:
*
*   * what its own declarations declare (`localVars` reads VAR/VAR_INPUT/
*     VAR_EXTERNAL… alike, so a hand-written VAR_EXTERNAL counts);
*   * the project's mapped I/O tags - the build declares those for you
*     (spec/io-tags.md);
*   * the function-block instances the DIAGRAM places, which the generator
*     declares from the drawing (§5.3) - `onTime`, and so `onTime.Q`.
*
* That is the whole vocabulary: WasmPLC generates the CONFIGURATION from
* wasmplc.json, so there is no hand-written VAR_GLOBAL anywhere else for a
* name to come from. Folded uppercase, since IEC is case-insensitive. */
function knownNames(doc, catalog, ioTags) {
	const names = /* @__PURE__ */ new Set();
	if (doc.pouType === "function") names.add(doc.pou.trim().toUpperCase());
	for (const name of localVars(doc.declarations)) names.add(name.toUpperCase());
	for (const tag of ioTags) names.add(tag.trim().toUpperCase());
	for (const node of doc.nodes) if (node.kind === "block" && node.instance && lookupBlock(catalog, node.type)?.class === "fb") names.add(node.instance.toUpperCase());
	return names;
}
/** Is this reference resolvable? Only the FIRST segment is checked: for
* `onTime.Q` or `mixer.tank.level` what has to exist here is `onTime` /
* `mixer`; whether the field beyond it exists is matiec's call, and
* guessing at it would produce confident wrong diagnostics on structs. */
function isKnownReference(text, known) {
	return known.has(text.trim().split(".")[0].toUpperCase());
}
/** Says the four ways a name can come to exist, because "not declared" on
* its own leaves a beginner nowhere - and mapping a channel, adding a
* global or placing a block is as much a declaration here as typing one. */
function undeclared(text) {
	return `is not declared - add "${text.trim().split(".")[0]}" to the declarations, map it as an I/O channel, add it to Global variables, or place the block that provides it`;
}
/** A node's label for diagnostics - what the user sees on the diagram. */
function nodeLabel(n) {
	if (n.kind === "block") return n.instance ? `${n.type} "${n.instance}"` : n.type;
	if (n.kind === "rail") return "the power rail";
	if (n.kind === "contact") return `contact "${n.variable}"`;
	if (n.kind === "coil") return `coil "${n.variable}"`;
	return `${n.kind === "in" ? "input" : "output"} "${n.expression}"`;
}
/** Every piece of user-written text in a diagram that could name a symbol:
* contact/coil variables and input/output expressions (a block pin's
* literal is an input node like any other). Matched with word boundaries,
* the way the build's VAR_EXTERNAL splice matches its tags
* (wasmplc-toolchain/wasmplc-build/src/project_io.rs). */
function documentText(doc) {
	const parts = [];
	for (const n of doc.nodes) if (n.kind === "contact" || n.kind === "coil") parts.push(n.variable);
	else if (n.kind === "in" || n.kind === "out") parts.push(n.expression);
	return parts.join("\n");
}
/** matiec rejects a POU whose declaration part is empty - it dies with
* "unknown error in program declaration", which names neither the POU nor
* the reason - so SOMETHING has to declare a variable. Three things can,
* and only one of them is the user's own VAR block:
*
*   * the generator's: every function-block instance and edge trigger in
*     the diagram gets a declaration emitted for it (§5.3);
*   * the build's: a POU referencing a MAPPED I/O tag gets a matching
*     `VAR_EXTERNAL` spliced in (spec/io-tags.md, wasmplc-toolchain/wasmplc-build/src/project_io.rs) -
*     the whole point of mapping a channel is that you don't declare it.
*
* Reporting "no variable declarations" in either case is a false error on
* a diagram that builds perfectly well: florin deleted the VAR block from
* a ladder whose only variable was his relay board's channel 0, and was
* told to declare something the build declares for him. */
function declarationsComeFromElsewhere(doc, catalog, ioTags) {
	if (doc.nodes.some((n) => n.kind === "block" && !!n.instance && lookupBlock(catalog, n.type)?.class === "fb" || n.kind === "contact" && (n.modifier === "rising" || n.modifier === "falling"))) return true;
	const text = documentText(doc);
	for (const tag of ioTags) {
		const name = tag.trim();
		if (name && new RegExp(`\\b${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`, "i").test(text)) return true;
	}
	return false;
}
/**
* `ioTags` is the project's mapped I/O symbol names (io-map-parse's
* `ioSymbolNames`). Absent - a caller that has no project to ask - the
* check simply falls back to "only what the diagram itself declares".
*/
/** What is wrong with a contact's TEST expression, if anything.
*
* Three checks, and no fourth: matiec is the authority on ST, so this
* reports only what the diagram knows better - an assignment where a
* comparison was meant, parentheses that do not close, and names this POU
* has no vocabulary for. Anything else it cannot classify, it passes. */
function testProblems(text, known) {
	const out = [];
	const trimmed = text.trim();
	if (trimmed.includes(":=")) {
		out.push(err(`contact ${JSON.stringify(trimmed)} assigns - a contact only TESTS, so use "=" to compare`));
		return out;
	}
	if (unbalancedParens(trimmed)) {
		out.push(err(`contact ${JSON.stringify(trimmed)} has unbalanced parentheses`));
		return out;
	}
	for (const name of expressionNames(trimmed)) if (!isKnownReference(name, known)) out.push(err(`${JSON.stringify(name)} in contact ${JSON.stringify(trimmed)} ${undeclared(name)}`));
	if (out.length === 0 && looksUnfinished(trimmed)) out.push(warn(`contact ${JSON.stringify(trimmed)} has no operator in it - a test needs one, e.g. "temp > 50"`));
	for (const address of directAddresses(trimmed)) out.push(warn(directAddressWarning(`contact ${JSON.stringify(trimmed)}`, address)));
	return out;
}
/** Every ref a node reads, whatever kind it is - the validator's own small
* version of fbd-graph's `refsOf`, kept here so this module stays free of
* the graph analysis it feeds. */
function readerRefs(node) {
	if (node.kind === "out") return node.source ? [node.source] : [];
	if (node.kind === "block") return node.inputs.flatMap((i) => i.source ? [i.source] : []);
	if (node.kind === "contact" || node.kind === "coil") return node.sources;
	return [];
}
function validateFbdDocument(doc, catalog, ioTags = []) {
	const out = [];
	if (!isValidIecIdentifier(doc.pou)) out.push(err(`POU name ${JSON.stringify(doc.pou)} ${identifierProblem(doc.pou)}`));
	if (doc.declarations.trim() === "" && !declarationsComeFromElsewhere(doc, catalog, ioTags)) out.push(err("the POU has no variable declarations - matiec rejects a POU without a VAR block. Declare a variable, use a function block, or reference a mapped I/O tag or a global variable (the build declares those for you)."));
	if (blockMixesLocated(doc.declarations)) out.push(err("a VAR block mixes located declarations (AT %IX0.0) with plain ones - matiec refuses that. Put the plain declarations in their own VAR ... END_VAR block."));
	{
		const clash = localVars(doc.declarations).find((v) => v.toUpperCase() === doc.pou.trim().toUpperCase());
		if (clash) out.push(err(`${JSON.stringify(clash)} is also the name of this POU - matiec refuses that. Rename one of them.`));
	}
	if (doc.pouType === "function") {
		for (const n of doc.nodes) if (n.kind === "contact" && (n.modifier === "rising" || n.modifier === "falling")) out.push(err("an edge contact compares this scan with the last one, and a function remembers nothing between calls - make this document a function block", n.id));
		const name = doc.pou.trim().toUpperCase();
		if (!doc.nodes.some((n) => n.kind === "out" && n.expression.trim().toUpperCase() === name || n.kind === "coil" && n.variable.trim().toUpperCase() === name)) out.push(err(`nothing assigns ${doc.pou} - a function returns the value written to its own name, so name an output (or a coil) ${doc.pou}`));
	}
	const byId = /* @__PURE__ */ new Map();
	for (const n of doc.nodes) {
		if (byId.has(n.id)) out.push(err(`duplicate node id ${JSON.stringify(n.id)}`, n.id));
		byId.set(n.id, n);
	}
	const consumed = /* @__PURE__ */ new Set();
	const checkRef = (ref, where, node) => {
		if (ref === null) {
			out.push(err(`${where} is not connected`, node.id));
			return;
		}
		const target = byId.get(ref.node);
		if (!target) {
			out.push(err(`${where} points at node ${JSON.stringify(ref.node)}, which does not exist`, node.id));
			return;
		}
		if (target.kind === "out" || target.kind === "coil") {
			out.push(err(`${where} reads ${nodeLabel(target)}, which is a sink and produces no value`, node.id));
			return;
		}
		consumed.add(ref.node);
		if (target.kind === "block") {
			const spec = lookupBlock(catalog, target.type);
			if (spec?.class === "fb" && ref.pin === void 0) out.push(err(`${where} reads ${nodeLabel(target)} without naming an output pin (e.g. Q)`, node.id));
			if (spec && spec.class !== "fb" && ref.pin !== void 0 && !(ref.pin === "ENO" && isEnabledFunction(target, catalog))) out.push(err(`${where} names pin ${JSON.stringify(ref.pin)}, but ${target.type} has a single result`, node.id));
		} else if (target.kind !== "rail" && target.kind !== "contact" && ref.pin !== void 0) out.push(err(`${where} names a pin on ${nodeLabel(target)}, which has none`, node.id));
	};
	const known = knownNames(doc, catalog, ioTags);
	const instances = /* @__PURE__ */ new Map();
	for (const n of doc.nodes) if (n.kind === "in") {
		if (n.expression.trim() === "") out.push(err("an input node has no variable or literal", n.id));
		for (const address of directAddresses(n.expression)) out.push(warn(directAddressWarning(`input ${JSON.stringify(n.expression.trim())}`, address), n.id));
	} else if (n.kind === "out") {
		const stores = n.source && n.source.pin === void 0 ? byId.get(n.source.node) : void 0;
		const isDestination = !!stores && isEnabledFunction(stores, catalog);
		if (n.expression.trim() === "") {
			if (!isDestination) out.push(err("an output node has no variable", n.id));
		} else if (!isVariableReference(n.expression)) out.push(err(`output ${JSON.stringify(n.expression)} ${nameProblem(n.expression)}`, n.id));
		else if (!isKnownReference(n.expression, known)) out.push(err(`output ${JSON.stringify(n.expression)} ${undeclared(n.expression)}`, n.id));
		checkRef(n.source, `output ${JSON.stringify(n.expression)}`, n);
	} else if (n.kind === "rail") {} else if (n.kind === "contact" || n.kind === "coil") {
		if (n.variable.trim() === "") out.push(err(`a ${n.kind} has no variable - a rung element must test or drive one`, n.id));
		else if (isVariableReference(n.variable) || n.kind === "contact" && /^(TRUE|FALSE)$/i.test(n.variable.trim())) {
			if (!/^(TRUE|FALSE)$/i.test(n.variable.trim()) && !isKnownReference(n.variable, known)) out.push(err(`${n.kind} ${JSON.stringify(n.variable)} ${undeclared(n.variable)}`, n.id));
		} else if (n.kind === "coil") out.push(err(`coil ${JSON.stringify(n.variable)} ${nameProblem(n.variable)}`, n.id));
		else for (const problem of testProblems(n.variable, known)) out.push({
			...problem,
			node: n.id
		});
		if (n.sources.length === 0) out.push(err(`${nodeLabel(n)} is not connected to a rung`, n.id));
		for (const [i, ref] of n.sources.entries()) checkRef(ref, `${nodeLabel(n)} input ${n.sources.length > 1 ? i + 1 : ""}`.trim(), n);
	} else {
		const spec = lookupBlock(catalog, n.type);
		if (doc.pouType === "function" && spec?.class === "fb" && n.type.trim().toUpperCase() !== doc.pou.trim().toUpperCase()) out.push(err(`${n.type} is a function block, and a function has no memory to hold one - make this document a function block, or use an operator instead`, n.id));
		else if (n.type.trim().toUpperCase() === doc.pou.trim().toUpperCase()) out.push(err(doc.pouType === "function" ? `${n.type} cannot call itself - a POU is compiled before it can be used, so recursion has nothing to call` : `${n.type} cannot contain an instance of itself - a function block has no size if it does`, n.id));
		else if (!spec) out.push(err(`unknown block type ${JSON.stringify(n.type)} - not an operator, a standard block, or a POU in this project`, n.id));
		else if (spec.class === "fb") {
			if (!n.instance) out.push(err(`${n.type} is a function block and needs an instance name`, n.id));
			else if (!isValidIecIdentifier(n.instance)) out.push(err(`instance name ${JSON.stringify(n.instance)} ${identifierProblem(n.instance)}`, n.id));
			else {
				const prev = instances.get(n.instance.toUpperCase());
				if (prev && prev.type.toUpperCase() !== n.type.toUpperCase()) out.push(err(`instance ${JSON.stringify(n.instance)} is used for both ${prev.type} and ${n.type}`, n.id));
				else if (prev) prev.count++;
				else instances.set(n.instance.toUpperCase(), {
					type: n.type,
					count: 1
				});
			}
		} else if (n.instance) out.push(err(`${n.type} is ${spec.class === "operator" ? "an operator" : "a function"} and has no instance - it holds no state`, n.id));
		if (spec) {
			const known = new Set(spec.pins.map((p) => p.toUpperCase()));
			for (const input of n.inputs) {
				const ordinal = spec.extensible && /^IN\d+$/i.test(input.pin);
				if (input.pin === "EN" && spec.class !== "fb") {
					checkRef(input.source, `${nodeLabel(n)} EN (the rung)`, n);
					continue;
				}
				if (!known.has(input.pin.toUpperCase()) && !ordinal) out.push(err(`${nodeLabel(n)} has no input pin ${JSON.stringify(input.pin)}`, n.id));
				checkRef(input.source, `${nodeLabel(n)} pin ${input.pin}`, n);
			}
			const given = new Set(n.inputs.map((p) => p.pin.toUpperCase()));
			for (const pin of spec.pins) if (!given.has(pin.toUpperCase())) out.push(err(`${nodeLabel(n)} pin ${pin} is missing`, n.id));
		}
	}
	for (const [name, info] of instances) if (info.count > 1) out.push(warn(`${info.count} blocks call instance ${JSON.stringify(name)} - it is one ${info.type}, called ${info.count} times per scan`));
	for (const n of doc.nodes) {
		if (n.kind !== "block" || consumed.has(n.id)) continue;
		if (lookupBlock(catalog, n.type)?.class === "fb") continue;
		out.push(warn(`${nodeLabel(n)} result is not used by anything`, n.id));
	}
	for (const n of doc.nodes) {
		if (!isEnabledFunction(n, catalog)) continue;
		const destination = destinationOf(doc, n.id);
		if (!destination || destination.expression.trim() === "") out.push(err(`nothing stores the result of ${nodeLabel(n)} - a function in a rung computes a value, so it needs a destination variable`, n.id));
		for (const reader of doc.nodes) for (const ref of readerRefs(reader)) {
			if (ref.node !== n.id) continue;
			const isEno = ref.pin === "ENO";
			const isDestination = reader.kind === "out" && ref.pin === void 0;
			if (!isEno && !isDestination) out.push(err(`${nodeLabel(reader)} reads ${nodeLabel(n)} as a value, but the rung only runs it when energized - store the result and read that variable instead`, reader.id));
		}
	}
	if (!out.some((d) => d.severity === "error")) {
		const label = (id) => {
			const n = byId.get(id);
			return n ? nodeLabel(n) : id;
		};
		for (const cycle of fbdCycles(doc, catalog)) out.push(err(`combinational loop: ${cycle.map(label).join(" → ")} → ${label(cycle[0])}. A loop only makes sense through a function block, whose output holds last scan's value.`, cycle[0]));
		for (const w of fbdGraphWarnings(doc, catalog)) out.push(warn(w.message, w.node));
	}
	return out;
}
//#endregion
//#region src/lib/graphical/lblk-model.ts
/** File extension for loop-block programs: a "loop block" is the kind
* that runs inside the scan loop (florin, 2026-10-20, spec/blockly.md
* §7.4). The kind that runs outside it will get its own name. */
var LBLK_EXTENSION = ".lblk";
function isLblkFileName(name) {
	return name.toLowerCase().endsWith(LBLK_EXTENSION);
}
var LblkDocError = class extends Error {};
new Map([
	"type",
	"id",
	"x",
	"y",
	"collapsed",
	"deletable",
	"movable",
	"editable",
	"enabled",
	"disabledReasons",
	"inline",
	"data",
	"extraState",
	"icons",
	"fields",
	"inputs",
	"next",
	"shadow",
	"block",
	"languageVersion",
	"blocks",
	"variables"
].map((key, i) => [key, i]));
function fail(msg) {
	throw new LblkDocError(msg);
}
function asObject(v, where) {
	if (typeof v !== "object" || v === null || Array.isArray(v)) fail(`${where} must be an object`);
	return v;
}
/** Parse a `.lblk` file's content. Throws LblkDocError with a message fit
* for the UI when the content is not a loop-block document. */
function parseLblkDocument(content) {
	let raw;
	try {
		raw = JSON.parse(content);
	} catch (e) {
		fail(`not valid JSON: ${e instanceof Error ? e.message : String(e)}`);
	}
	const obj = asObject(raw, "document");
	if (obj.kind !== "lblk") fail(`document kind is ${JSON.stringify(obj.kind)}, expected "lblk"`);
	if (obj.version !== 0) fail(`unsupported lblk document version ${JSON.stringify(obj.version)}`);
	const pouType = obj.pouType ?? "program";
	if (pouType !== "program" && pouType !== "function_block") fail(`pouType ${JSON.stringify(pouType)} is not one Blockly makes - a program or a function block (spec/blockly.md §7.2)`);
	if (typeof obj.pou !== "string") fail("pou must be a string");
	const declarations = obj.declarations ?? "";
	if (typeof declarations !== "string") fail("declarations must be a string");
	const workspace = asObject(obj.workspace ?? {}, "workspace");
	if (workspace.blocks !== void 0) {
		const top = asObject(workspace.blocks, "workspace.blocks");
		if (!Array.isArray(top.blocks)) fail("workspace.blocks.blocks must be an array");
	}
	return {
		kind: "lblk",
		version: 0,
		pou: obj.pou,
		pouType,
		declarations,
		workspace
	};
}
//#endregion
//#region src/lib/hmi/screen-model.ts
var SCREEN_EXTENSION = ".screen";
function isScreenFileName(name) {
	return name.toLowerCase().endsWith(SCREEN_EXTENSION);
}
//#endregion
//#region src/lib/project/side-files.ts
var STORED_IO_MAP = /^io\/([A-Za-z0-9][A-Za-z0-9._-]*)\.json$/;
/** A map put away for another controller than the one being worked on:
* `io/<controller id>.json`. Not `io_map.json`. */
var isStoredIoMap = (name) => STORED_IO_MAP.test(name);
/** Whether `name` is one of them - a project file the build never sees
* and no task schedules. */
var isSideFile = (name) => name === "sim/wiring.json" || isStoredIoMap(name);
//#endregion
//#region src/lib/project/pictures.ts
/** Extension -> media type: what a browser draws, and what the Workbench
* can turn into a panel's pixels. The server's PICTURE_TYPES. */
var PICTURE_TYPES = {
	".png": "image/png",
	".jpg": "image/jpeg",
	".jpeg": "image/jpeg"
};
function pictureType(name) {
	const lower = name.toLowerCase();
	for (const [ext, media] of Object.entries(PICTURE_TYPES)) if (lower.endsWith(ext)) return media;
	return null;
}
var isPictureFileName = (name) => pictureType(name) !== null;
//#endregion
//#region src/lib/project/file-memo.ts
/** `work`, remembered per file for as long as its content is the same
* string. `work` must depend on nothing but the file it is given, and
* what it returns is shared between callers: read, never changed. A
* `work` that throws is not remembered - it throws again the next time. */
function memoPerFile(work) {
	const kept = /* @__PURE__ */ new Map();
	return (file) => {
		const had = kept.get(file.name);
		if (had && had.content === file.content) return had.made;
		const made = work(file);
		if (kept.size >= MAX_FILES) kept.clear();
		kept.set(file.name, {
			content: file.content,
			made
		});
		return made;
	};
}
var MAX_FILES = 1e3;
//#endregion
//#region src/lib/project/io-map-parse.ts
/** The reserved project filename (ARCHITECTURE.md §7): the server's build
* router pulls exactly this name out of the file list as --io-map, so the
* tree, the editor's read-only policy, and the build all agree by name. */
var IO_MAP_FILE_NAME = "io_map.json";
var EMPTY = {
	buses: [],
	ioModules: [],
	channels: [],
	fileName: null,
	warnings: []
};
function isRecord(v) {
	return typeof v === "object" && v !== null && !Array.isArray(v);
}
function asArray(v) {
	return Array.isArray(v) ? v : [];
}
function parseIoMap(files) {
	const file = files.find((f) => f.name === IO_MAP_FILE_NAME);
	if (!file) return EMPTY;
	const warnings = [];
	let raw;
	try {
		raw = JSON.parse(file.content);
	} catch {
		return {
			...EMPTY,
			fileName: file.name,
			warnings: ["io_map.json is not valid JSON"]
		};
	}
	if (!isRecord(raw)) return {
		...EMPTY,
		fileName: file.name,
		warnings: ["io_map.json must be a JSON object"]
	};
	if (raw.version !== 0) warnings.push(`unsupported io_map version ${JSON.stringify(raw.version)} (expected 0)`);
	const buses = [];
	const busByName = /* @__PURE__ */ new Map();
	for (const b of asArray(raw.buses)) {
		if (!isRecord(b) || typeof b.name !== "string" || typeof b.kind !== "string") {
			warnings.push("bus entry missing name/kind");
			continue;
		}
		if (busByName.has(b.name)) {
			warnings.push(`bus '${b.name}' declared more than once`);
			continue;
		}
		const bus = {
			name: b.name,
			kind: b.kind,
			params: isRecord(b.params) ? b.params : {}
		};
		buses.push(bus);
		busByName.set(bus.name, bus);
	}
	const devices = [];
	const deviceNames = /* @__PURE__ */ new Set();
	for (const d of asArray(raw.io_modules ?? raw.devices)) {
		if (!isRecord(d) || typeof d.name !== "string") {
			warnings.push("I/O module entry missing name");
			continue;
		}
		if (deviceNames.has(d.name)) {
			warnings.push(`I/O module '${d.name}' declared more than once`);
			continue;
		}
		if (typeof d.bus !== "string" || !busByName.has(d.bus)) {
			warnings.push(`I/O module '${d.name}' references undeclared bus '${String(d.bus)}'`);
			continue;
		}
		devices.push({
			name: d.name,
			bus: d.bus,
			descriptor: typeof d.descriptor === "string" ? d.descriptor.split("@", 1)[0] || "?" : "?",
			driver: typeof d.driver === "string" ? d.driver : typeof d.protocol === "string" ? d.protocol : "?",
			params: isRecord(d.params) ? d.params : {},
			refreshHz: typeof d.refresh_hz === "number" ? d.refresh_hz : 0,
			...d.clear_invalid_inputs === true ? { clearInvalidInputs: true } : {},
			...d.fault_on_loss === true ? { faultOnLoss: true } : {}
		});
		deviceNames.add(d.name);
	}
	const channels = [];
	for (const c of asArray(raw.channels)) {
		if (!isRecord(c) || typeof c.owner !== "string" || typeof c.channel !== "string" || typeof c.at !== "string" || c.direction !== "input" && c.direction !== "output") {
			warnings.push("channel entry missing owner/channel/direction/at");
			continue;
		}
		if (!deviceNames.has(c.owner) && !busByName.has(c.owner)) {
			warnings.push(`channel owner '${c.owner}' is neither a declared I/O module nor a gpio bus`);
			continue;
		}
		if (channels.some((x) => x.owner === c.owner && x.channel === c.channel && x.direction === c.direction)) {
			warnings.push(`channel '${c.owner}.${c.channel}' (${c.direction}) declared more than once`);
			continue;
		}
		const low = busByName.get(c.owner)?.params.active_low;
		const line = Number(/(\d+)$/.exec(c.channel)?.[1]);
		channels.push({
			owner: c.owner,
			channel: c.channel,
			location: c.at,
			direction: c.direction,
			...Array.isArray(low) && low.includes(line) ? { inverted: true } : {},
			...typeof c.label === "string" && c.label ? { label: c.label } : {},
			...c.kind === "analog" ? { kind: "analog" } : {},
			...c.kind === "rgb" ? { kind: "rgb" } : {},
			...c.kind === "health" ? { kind: "health" } : {},
			...c.kind === "pwm" ? {
				kind: "pwm",
				...typeof c.freq_hz === "number" ? { freqHz: c.freq_hz } : {},
				...c.on_stop === "hold" ? { holdOnStop: true } : {}
			} : {}
		});
	}
	const mountOrder = asArray(raw.mount_order).filter((n) => typeof n === "string" && deviceNames.has(n));
	return {
		buses,
		ioModules: devices,
		channels,
		...mountOrder.length > 0 ? { mountOrder: [...new Set(mountOrder)] } : {},
		fileName: file.name,
		warnings
	};
}
/** The name a program references a channel by: its symbolic tag when set,
* else the device `{owner}_{channel}` name (wasmplc-toolchain/wasmplc-build/src/project_io.rs's
* `generate_global_block`, spec/io-tags.md). One rule, in one place: the
* editor's completions, the build payload and project_io.py must agree on
* it or a tag would autocomplete under a name the build never declares. */
function ioSymbolName(channel) {
	return channel.label || `${channel.owner}_${channel.channel}`;
}
/** Every I/O symbol this project's map declares. These are declared FOR
* the user: the build splices the matching `VAR_EXTERNAL` into each POU
* that references one, which is why a POU using only mapped I/O needs no
* VAR block of its own. */
/** The IEC type a channel compiles to (project_io.py `_iec_type`): an INT
* duty or millivolts for a PWM output or analog input, a DWORD colour for
* an RGB LED, BOOL otherwise. */
function ioChannelType(channel) {
	if (channel.kind === "rgb") return "DWORD";
	return channel.kind === "pwm" || channel.kind === "analog" ? "INT" : "BOOL";
}
function ioSymbolNames(files) {
	return parseIoMap(files).channels.map(ioSymbolName);
}
//#endregion
//#region src/lib/editor/var-table.ts
var QUALIFIERS = /* @__PURE__ */ new Set([
	"CONSTANT",
	"RETAIN",
	"NON_RETAIN",
	"PERSISTENT"
]);
var POU_START = /^(PROGRAM|FUNCTION_BLOCK|FUNCTION|CONFIGURATION|RESOURCE)$/i;
var POU_END = /^END_(PROGRAM|FUNCTION_BLOCK|FUNCTION|CONFIGURATION|RESOURCE)$/i;
var DECL = /^([A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)*)\s*(?:AT\s+(%[A-Za-z]+[\d.*]*))?\s*:(?!=)\s*([\s\S]*?)\s*(?::=\s*([\s\S]*?))?\s*$/i;
/** Words outside comments and strings, and where `;` ends a statement at
* nesting depth 0 - the two things the reader needs, found in one pass so
* a `;` or an `END_VAR` inside a comment cannot fool either. */
function scan(text) {
	const words = [];
	const semis = [];
	const inComment = new Uint8Array(text.length);
	let depth = 0;
	let i = 0;
	while (i < text.length) {
		const c = text[i];
		if (c === "(" && text[i + 1] === "*") {
			const close = text.indexOf("*)", i + 2);
			const stop = close < 0 ? text.length : close + 2;
			inComment.fill(1, i, stop);
			i = stop;
			continue;
		}
		if (c === "/" && text[i + 1] === "/") {
			const nl = text.indexOf("\n", i);
			const stop = nl < 0 ? text.length : nl;
			inComment.fill(1, i, stop);
			i = stop;
			continue;
		}
		if (c === "'" || c === "\"") {
			const close = text.indexOf(c, i + 1);
			i = close < 0 ? text.length : close + 1;
			continue;
		}
		if (c === "(" || c === "[") depth++;
		else if (c === ")" || c === "]") depth = Math.max(0, depth - 1);
		else if (c === ";" && depth === 0) semis.push(i);
		if (/[A-Za-z_]/.test(c)) {
			let j = i + 1;
			while (j < text.length && /\w/.test(text[j])) j++;
			words.push({
				word: text.slice(i, j),
				start: i,
				end: j
			});
			i = j;
			continue;
		}
		i++;
	}
	return {
		words,
		semis,
		inComment
	};
}
function lineStartOf(text, at) {
	return text.lastIndexOf("\n", at - 1) + 1;
}
function lineEndOf(text, at) {
	const nl = text.indexOf("\n", at);
	return nl < 0 ? text.length : nl;
}
/** The text with its comments blanked out (same length, same offsets). */
function uncommented(text, from, to, inComment) {
	let out = "";
	for (let i = from; i < to; i++) out += inComment[i] ? " " : text[i];
	return out;
}
/** Every VAR block in `text`, and every declaration in them as a row. */
function parseDeclarations(text) {
	const { words, semis, inComment } = scan(text);
	const blocks = [];
	const rows = [];
	let unreadable = 0;
	let pou = null;
	for (let w = 0; w < words.length; w++) {
		const { word, start } = words[w];
		if (POU_START.test(word) && words[w + 1]) {
			pou = words[w + 1].word;
			continue;
		}
		if (POU_END.test(word)) {
			pou = null;
			continue;
		}
		if (!/^VAR(_\w+)?$/i.test(word)) continue;
		let headerEnd = words[w].end;
		const qualifiers = [];
		while (words[w + 1] && QUALIFIERS.has(words[w + 1].word.toUpperCase())) {
			w++;
			qualifiers.push(words[w].word.toUpperCase());
			headerEnd = words[w].end;
		}
		const close = words.findIndex((t, k) => k > w && /^END_VAR$/i.test(t.word));
		if (close < 0) break;
		const endStart = words[close].start;
		const kind = word.toUpperCase();
		const blockIndex = blocks.length;
		blocks.push({
			kind,
			qualifiers,
			scope: [kind, ...qualifiers].join(" "),
			pou,
			start,
			headerEnd,
			endStart,
			end: words[close].end
		});
		let from = headerEnd;
		for (const semi of semis) {
			if (semi <= headerEnd || semi >= endStart) continue;
			const raw = uncommented(text, from, semi, inComment);
			const lead = raw.length - raw.trimStart().length;
			const statementStart = from + lead;
			const m = DECL.exec(raw.trim());
			if (!m) {
				if (raw.trim()) unreadable++;
				from = semi + 1;
				continue;
			}
			const lineEnd = lineEndOf(text, semi);
			const after = text.slice(semi + 1, lineEnd);
			let end = semi + 1;
			let comment = "";
			let commentStyle = "block";
			const block = /^\s*\(\*([\s\S]*?)\*\)\s*$/.exec(after);
			const line = /^\s*\/\/(.*)$/.exec(after);
			if (block) {
				comment = block[1].trim();
				end = lineEnd - (after.length - after.trimEnd().length);
			} else if (line) {
				comment = line[1].trim();
				commentStyle = "line";
				end = lineEnd;
			}
			const lineStart = lineStartOf(text, statementStart);
			const before = text.slice(lineStart, statementStart);
			const ownsLine = before.trim() === "" && text.slice(end, lineEnd).trim() === "";
			rows.push({
				block: blockIndex,
				name: m[1].replace(/\s*,\s*/g, ", "),
				address: m[2] ?? "",
				type: m[3].replace(/\s+/g, " ").trim(),
				init: (m[4] ?? "").replace(/\s+/g, " ").trim(),
				comment,
				commentStyle,
				start: statementStart,
				end,
				ownsLine,
				lineStart,
				lineEnd,
				indent: ownsLine ? before : ""
			});
			from = semi + 1;
		}
		w = close;
	}
	return {
		blocks,
		rows,
		unreadable
	};
}
//#endregion
//#region src/lib/project/globals-file.ts
var GLOBALS_FILE_NAME = "globals.gvl";
/** Every global globals.gvl declares, one per name (`a, b : INT` is two),
* in file order. A file mid-edit yields what it can, like the table. */
function globalVars(files) {
	const file = files.find((f) => f.name === GLOBALS_FILE_NAME);
	if (!file) return [];
	const decl = parseDeclarations(file.content);
	return decl.rows.flatMap((row) => {
		const block = decl.blocks[row.block];
		if (block.kind !== "VAR_GLOBAL") return [];
		return row.name.split(",").map((name) => ({
			name: name.trim(),
			type: row.type,
			init: row.init,
			comment: row.comment,
			constant: block.qualifiers.includes("CONSTANT"),
			retain: block.qualifiers.includes("RETAIN")
		}));
	});
}
/** Every name the build declares FOR the user: the I/O map's tags and
* globals.gvl's globals. A POU - or a drawing - that uses only these
* needs no declaration of its own, because the build splices the
* `VAR_EXTERNAL` in (spec/io-tags.md). */
function declaredForYou(files) {
	return [...ioSymbolNames(files), ...globalVars(files).map((g) => g.name)];
}
/** `declaredForYou`, with each name's type: the I/O map's channels are
* BOOL, or INT for a PWM duty (project_io.py), the globals say theirs. Takes the two lists
* rather than the files, so the editor - which has them already - and the
* build reach the same answer the same way. */
function namesDeclaredForYou(io, globals) {
	return [...io.map((c) => ({
		name: c.name,
		type: c.type ?? "BOOL",
		writable: c.direction === "output"
	})), ...globals.map((g) => ({
		name: g.name,
		type: g.type,
		writable: !g.constant
	}))];
}
/** `namesDeclaredForYou` for a project's files - what the build passes. */
function declaredForYouTyped(files) {
	return namesDeclaredForYou(parseIoMap(files).channels.map((c) => ({
		name: ioSymbolName(c),
		direction: c.direction,
		type: ioChannelType(c)
	})), globalVars(files));
}
function isPyFileName(name) {
	return name.toLowerCase().endsWith(".py");
}
/** A Python task file declares one schedulable unit named by its stem
* (spec/languages.md §4) - `supervisor.py` is the POU `supervisor` the
* task config's instance references. */
function pyPouName(name) {
	return name.replace(/\.[^.]+$/, "");
}
/** Does this Python source define the task body the runtime calls? A
* top-level `def scan():` makes the file a TASK; a file without one is a
* LIBRARY other files import and nothing schedules (spec/libraries.md
* §1). The build decides the same thing with `ast`
* (wasmplc-toolchain/wasmplc-build/src/py_tasks.rs, declares_scan) - this is the Workbench's read
* of the same rule, so the chip and the build agree about what a file is.
*
* Column zero is the whole test: an indented `def scan` is a method or a
* nested function, and the build would not call it either. */
function declaresPyScan(source) {
	return /^def[ \t]+scan[ \t]*\(/m.test(source);
}
function fileKind(name) {
	if (name === "io_map.json") return "iomap";
	if (isStoredIoMap(name)) return "iomap-other";
	if (name === "sim/wiring.json") return "sim-wiring";
	if (name === "globals.gvl") return "gvl";
	if (isSfcFileName(name)) return "sfc";
	if (isFbdFileName(name)) return "fbd";
	if (isLdFileName(name)) return "ld";
	if (isLblkFileName(name)) return "lblk";
	if (isScreenFileName(name)) return "screen";
	if (isPictureFileName(name)) return "image";
	if (isPyFileName(name)) return "mpy";
	if (name.toLowerCase().endsWith(".il")) return "il";
	return "st";
}
//#endregion
//#region src/lib/project/config-model.ts
var PROJECT_SCHEMA = "wasmplc.project/v0";
/** The wasmplc.json envelope, serialized - sent as a reserved build file so the
* server generates the CONFIGURATION from `config` (spec/task-config.md). */
function projectJsonContent(controller, config, version) {
	const envelope = {
		schema: PROJECT_SCHEMA,
		controller
	};
	if (version) envelope.version = version;
	envelope.config = config;
	return JSON.stringify(envelope, null, 2) + "\n";
}
var POU_DECL_RE = /^[ \t]*PROGRAM[ \t]+(\w+)[ \t]*$/gim;
/** The PROGRAM a file declares, whatever the file kind: `PROGRAM <name>`
* lines in ST text, and the document's `pou` for a graphical file - a
* `.sfc` chart or a `.fbd` diagram, whose generated ST declares exactly
* that PROGRAM at build time. A document with pouType function_block
* declares no PROGRAM; one that doesn't parse declares nothing.
*
* This is what scopes LIVE VALUES to the right instance, so a graphical
* kind missing from here doesn't just lose the task picker - its editor
* silently shows no live values at all. */
function* declaredProgramsIn(file) {
	if (isPyFileName(file.name)) {
		if (declaresPyScan(file.content)) yield pyPouName(file.name);
		return;
	}
	if (isScreenFileName(file.name) || isPictureFileName(file.name) || isSideFile(file.name)) return;
	if (isSfcFileName(file.name) || isFbdFileName(file.name) || isLdFileName(file.name) || isLblkFileName(file.name)) {
		const pou = documentProgram(file);
		if (pou !== null) yield pou;
		return;
	}
	for (const m of file.content.matchAll(POU_DECL_RE)) yield m[1];
}
/** The PROGRAM a graphical document declares, or null - for one that is a
* function block or a function, or that does not parse. Remembered for
* the document's text (file-memo.ts): this is asked of every file in the
* project by the tree, the editor and the build payload on every
* keystroke, and answering it means parsing the document. */
var documentProgram = memoPerFile((file) => {
	try {
		const doc = isSfcFileName(file.name) ? parseSfcDocument(file.content) : isLblkFileName(file.name) ? parseLblkDocument(file.content) : parseFbdDocument(file.content);
		return doc.pouType === "program" ? doc.pou : null;
	} catch {
		return null;
	}
});
/** Does this file declare something a task can schedule? False for a file
* that holds only library POUs - functions and function blocks, written or
* drawn - which is what decides where it goes in the concatenated build
* source (build-files.ts, spec/libraries.md §4a). */
function declaresProgram(file) {
	for (const _ of declaredProgramsIn(file)) return true;
	return false;
}
/** Files declaring a PROGRAM that an EARLIER file already declares -
* `fileName -> { pou, first }`.
*
* Worth its own function because the failure is otherwise undiagnosable.
* matiec does not report a duplicate POU as a duplicate: two `PROGRAM
* Blink` blocks in the concatenated project produce
*
*     Internal compiler error in file ../util/symtable.cc at line 120.
*
* with no file and no line (florin hit exactly this with a .ld and a
* .fbd both left on the seeded name). And nothing in the tree hinted at
* it either, because `declaredPouFiles` is keyed by POU with
* first-declaration-wins, so the SECOND file silently vanished from the
* unscheduled list - the one chip that would have drawn the eye. */
function duplicatePouFiles(files) {
	const firstFor = /* @__PURE__ */ new Map();
	const out = /* @__PURE__ */ new Map();
	for (const file of files) for (const pou of declaredProgramsIn(file)) {
		const key = pou.toUpperCase();
		const seen = firstFor.get(key);
		if (seen && seen.file !== file.name) {
			if (!out.has(file.name)) out.set(file.name, {
				pou,
				first: seen.file
			});
		} else if (!seen) firstFor.set(key, {
			file: file.name,
			pou
		});
	}
	return out;
}
//#endregion
//#region src/lib/project/declaration-order.ts
/** ST text is what this module reads; a diagram has already become ST by
* the time it gets here (buildPayload orders the GENERATED payload), and
* `io_map.json` / `.py` files are carried by name, not concatenated. */
function isStText(file) {
	return /\.(st|iecst|il)$/i.test(file.name);
}
/** Comments and string literals, blanked before anything is read out of
* ST text: a POU NAMED IN A COMMENT is not a use of it, and an invented
* dependency between two files is an invented cycle. */
var COMMENTS_AND_STRINGS = new RegExp(String.raw`\(\*[\s\S]*?\*\)|\/\*[\s\S]*?\*\/|\/\/[^\n]*|` + `${ST_STRING}|${ST_WSTRING}`, "g");
/** The POU names a file USES: the TYPE of every declared instance
* (`t : TON;`) and every call (`Doubled(x)`). Upper-cased - IEC is
* case-insensitive.
*
* Deliberately NOT "every identifier in the file". A variable named
* `motor` must not read as a use of a function block named `Motor`, and
* the cost of that mistake is not a redundant edge - it is a false CYCLE
* between two files that compile perfectly well today, reported as a
* build error. Instantiation and call are the only two ways one POU
* reaches another, so those are the only two shapes read here. */
function usedPouNames(text) {
	const src = text.replace(COMMENTS_AND_STRINGS, " ");
	const used = /* @__PURE__ */ new Set();
	for (const block of src.match(/\bVAR\w*\b[\s\S]*?\bEND_VAR\b/gi) ?? []) for (const m of block.matchAll(/:(?!=)\s*([A-Za-z_]\w*)/g)) used.add(m[1].toUpperCase());
	for (const m of src.matchAll(/([A-Za-z_]\w*)\s*\(/g)) used.add(m[1].toUpperCase());
	return used;
}
/** The project's files in an order matiec can compile: every POU declared
* before the POUs that use it, and - among files that do not depend on
* each other - libraries before programs, then project order.
*
* Throws when the uses form a CYCLE. That is not a rule of this build but
* of the language: one compilation unit, single pass, so "A's declaration
* needs B's and B's needs A's" has no order at all. Naming both files
* here is the whole point; matiec would report it at a call site, in
* generated text, without naming either. */
function declarationOrder(files) {
	const declaredBy = /* @__PURE__ */ new Map();
	files.forEach((file, i) => {
		if (!isStText(file)) return;
		for (const pou of extractPous([file])) {
			const key = pou.name.toUpperCase();
			if (!declaredBy.has(key)) declaredBy.set(key, i);
		}
	});
	const needs = files.map(() => /* @__PURE__ */ new Set());
	const feeds = files.map(() => []);
	files.forEach((file, i) => {
		if (!isStText(file)) return;
		for (const name of usedPouNames(file.content)) {
			const j = declaredBy.get(name);
			if (j === void 0 || j === i || needs[i].has(j)) continue;
			needs[i].add(j);
			feeds[j].push(i);
		}
	});
	const rank = (i) => declaresProgram(files[i]) ? 1 : 0;
	const before = (a, b) => rank(a) - rank(b) || a - b;
	const ready = files.map((_, i) => i).filter((i) => needs[i].size === 0);
	const pending = files.map((_, i) => needs[i].size);
	const out = [];
	while (ready.length > 0) {
		ready.sort(before);
		const next = ready.shift();
		out.push(files[next]);
		for (const dependent of feeds[next]) if (--pending[dependent] === 0) ready.push(dependent);
	}
	if (out.length === files.length) return out;
	const [a, b] = files.filter((_, i) => pending[i] > 0);
	const shared = [...usedPouNames(a.content)].filter((n) => extractPous([b]).some((p) => p.name.toUpperCase() === n)).slice(0, 3);
	throw new Error(`${a.name} and ${b?.name ?? "(another file)"} use POUs that each other declares` + (shared.length ? ` (${shared.join(", ")})` : "") + " - a project compiles as one file, so a POU must be declared before it is used, and files that need each other have no such order. Move what they share into a third file.");
}
//#endregion
//#region src/lib/graphical/sfc-generate.ts
function stepList(names) {
	return names.length === 1 ? names[0] : `(${names.join(", ")})`;
}
function emitStep(s, lines) {
	lines.push(`${s.initial ? "INITIAL_STEP" : "STEP"} ${s.name}:`);
	for (const a of s.associations) {
		const args = a.time === void 0 ? a.qualifier : `${a.qualifier}, ${a.time}`;
		lines.push(`    ${a.action}(${args});`);
	}
	lines.push("END_STEP");
	lines.push("");
}
function emitTransition(t, lines) {
	const priority = t.priority === null ? "" : ` (PRIORITY := ${t.priority})`;
	lines.push(`TRANSITION${priority} FROM ${stepList(t.from)} TO ${stepList(t.to)}`);
	lines.push(`    := ${t.condition.trim()};`);
	lines.push("END_TRANSITION");
	lines.push("");
}
/** Generate the textual-SFC POU for a document. Throws SfcDocError when the
* document has validation ERRORS (warnings generate fine) - callers on the
* build path validate first and surface diagnostics; this throw is the
* backstop that keeps a broken chart from reaching matiec as mystery text. */
function generateSfcSt(doc, ioTags = []) {
	const errors = validateSfcDocument(doc, ioTags).filter((d) => d.severity === "error");
	if (errors.length > 0) throw new SfcDocError(`SFC chart "${doc.pou}" has errors: ${errors.map((e) => e.message).join("; ")}`);
	const keyword = pouKeyword(doc.pouType);
	const footer = `END_${keyword}`;
	const lines = [`${keyword} ${doc.pou}`];
	const decls = doc.declarations.trim();
	if (decls) lines.push(decls);
	lines.push("");
	const initial = doc.steps.find((s) => s.initial);
	emitStep(initial, lines);
	for (const s of doc.steps) if (s !== initial) emitStep(s, lines);
	for (const t of doc.transitions) emitTransition(t, lines);
	for (const a of doc.actions) {
		lines.push(`ACTION ${a.name}:`);
		const body = a.body.replace(/\s+$/, "");
		if (body) lines.push(...body.split("\n").map((l) => l.trim() ? `    ${l}` : ""));
		lines.push("END_ACTION");
		lines.push("");
	}
	lines.push(footer);
	return lines.join("\n") + "\n";
}
/** The build-payload name for a chart's generated ST: `Main.sfc` →
* `Main.sfc.st`. Suffixing (not replacing) the extension keeps it from
* colliding with a hand-written `Main.st` in the same project. */
function generatedStName(sfcFileName) {
	return `${sfcFileName}.st`;
}
//#endregion
//#region src/lib/graphical/fbd-generate.ts
/** The generated ST file's name for a `.fbd` document - suffixed, not
* replaced, so `Main.fbd` and a hand-written `Main.st` can coexist without
* one silently overwriting the other in the build payload. */
function generatedFbdStName(fbdFileName) {
	return `${fbdFileName}.st`;
}
/** The synthesized edge-trigger instance for a rising/falling contact.
* Derived from the node id so it is stable across regenerations (the
* generated text is compared byte-for-byte against the deployed source),
* and a valid IEC identifier - which rules out a leading underscore. */
function edgeInstanceName(node) {
	return `${node.modifier === "rising" ? "RTRIG" : "FTRIG"}_${node.id.toUpperCase()}`;
}
/** Pins named IN1, IN2… are ordinal - the diagram's pin order IS the
* argument order, and a named argument would only add noise. Everything
* else (PT, CU, G, IN0, a user FB's own parameter names) is emitted named,
* because on those the name is the meaning. */
function isOrdinalPin(pin) {
	return /^IN\d+$/i.test(pin);
}
/** What a contact contributes to its rung. A plain name goes through as
* itself; an EXPRESSION (`temp > 50`, the comparison every ladder has) is
* parenthesised.
*
* Those parentheses are the generator's one concession to text it did not
* build: every other expression here is a CALL, so precedence never
* arises (§8 G1), and user text as a bare argument would be the single
* place that stopped being true. `AND(start, (temp > 50))` costs nothing
* and keeps the guarantee. A NEGATED contact needs none - `NOT(...)` is
* already a call, and its parentheses are the same parentheses. */
function contactTest(node) {
	const text = node.variable.trim();
	return isVariableReference(text) || /^(TRUE|FALSE)$/i.test(text) ? text : `(${text})`;
}
var Emitter = class {
	doc;
	catalog;
	nodes;
	constructor(doc, catalog) {
		this.doc = doc;
		this.catalog = catalog;
		this.nodes = new Map(doc.nodes.map((n) => [n.id, n]));
	}
	node(id) {
		const n = this.nodes.get(id);
		if (!n) throw new FbdDocError(`internal: node ${JSON.stringify(id)} vanished during generation`);
		return n;
	}
	/** The ST expression that reads `ref`. Recursive through inlined
	* operators, functions and rung elements; a function block terminates
	* the recursion as `instance.PIN`, because its call is a statement of
	* its own. */
	expression(ref) {
		const node = this.node(ref.node);
		if (node.kind === "in") return node.expression.trim();
		if (node.kind === "out" || node.kind === "coil") throw new FbdDocError(`internal: ${nodeLabel(node)} is a sink and cannot be read`);
		if (node.kind === "rail") return "TRUE";
		if (node.kind === "contact") return this.contact(node);
		const spec = lookupBlock(this.catalog, node.type);
		if (!spec) throw new FbdDocError(`unknown block type ${JSON.stringify(node.type)}`);
		if (spec.class === "fb") return `${node.instance}.${ref.pin}`;
		if (ref.pin === "ENO" && isEnabledFunction(node, this.catalog)) return this.enablePath(node);
		return `${node.type}(${this.args(node).join(", ")})`;
	}
	/** The rung path arriving at a rung element: its branches OR'd
	* together. One branch is just that branch; none is a diagram error
	* validate already refused. */
	path(sources) {
		const parts = sources.map((s) => this.expression(s));
		if (parts.length === 0) throw new FbdDocError("internal: rung element with no path");
		return parts.length === 1 ? parts[0] : `OR(${parts.join(", ")})`;
	}
	/** A contact ANDs its variable into the path. `AND(TRUE, x)` is dropped
	* to `x`: the rail contributes nothing to the logic and everything to
	* the noise. An EDGE contact reads its own trigger instance instead -
	* IEC's `--|P|--` fires on the edge of the CONTACT's variable, not of
	* the rung, so the trigger's CLK is the variable and its call is
	* emitted before every rung (see edgeTriggerCalls). */
	contact(node) {
		const path = this.path(node.sources);
		const tested = node.modifier === "negated" ? `NOT(${node.variable.trim()})` : node.modifier === "rising" || node.modifier === "falling" ? `${edgeInstanceName(node)}.Q` : contactTest(node);
		return path === "TRUE" ? tested : `AND(${path}, ${tested})`;
	}
	/** The rung expression arriving at a function box's EN pin. */
	enablePath(node) {
		const en = node.inputs.find((i) => i.pin === "EN");
		if (!en?.source) throw new FbdDocError(`${nodeLabel(node)} EN is not connected to a rung`);
		return this.expression(en.source);
	}
	/** Argument list for a call: positional for ordinal pins, named
	* otherwise. Pin ORDER is the document's, so an extensible AND with
	* IN1..IN4 emits its four arguments in the order they are drawn.
	*
	* EN is never an argument: it is not a parameter of the function, it is
	* the condition the whole call sits under (see `statement`). */
	args(node) {
		const enabled = isEnabledFunction(node, this.catalog);
		return node.inputs.flatMap((input) => {
			if (enabled && input.pin === "EN") return [];
			if (!input.source) throw new FbdDocError(`${nodeLabel(node)} pin ${input.pin} is not connected`);
			const value = this.expression(input.source);
			return [isOrdinalPin(input.pin) ? value : `${input.pin} := ${value}`];
		});
	}
	/** One sink's statement: an FB call, an assignment, or a coil. */
	statement(id) {
		const node = this.node(id);
		if (node.kind === "out") {
			if (!node.source) throw new FbdDocError(`output ${JSON.stringify(node.expression)} is not connected`);
			const target = node.expression.trim();
			const source = this.node(node.source.node);
			if (source.kind === "block" && isEnabledFunction(source, this.catalog)) return `IF ${this.enablePath(source)} THEN\n    ${target} := ${this.expression({ node: source.id })};\nEND_IF;`;
			return `${target} := ${this.expression(node.source)};`;
		}
		if (node.kind === "coil") return this.coil(node);
		if (node.kind !== "block") throw new FbdDocError(`internal: ${nodeLabel(node)} is not a statement`);
		return `${node.instance}(${this.args(node).join(", ")});`;
	}
	/** A coil drives its variable from the rung path. Set/reset coils are
	* the one place a statement is conditional: `S` and `R` LATCH, so they
	* must not write on a false rung (an unconditional `x := path` would
	* un-latch it - the classic ladder bug). Written as IF rather than
	* Beremiz's side-effecting expression builder (§5.2). */
	coil(node) {
		const path = this.path(node.sources);
		const target = node.variable.trim();
		switch (node.modifier) {
			case "negated": return `${target} := NOT(${path});`;
			case "set": return `IF ${path} THEN\n    ${target} := TRUE;\nEND_IF;`;
			case "reset": return `IF ${path} THEN\n    ${target} := FALSE;\nEND_IF;`;
			default: return `${target} := ${path};`;
		}
	}
	/** Edge contacts need a trigger instance each, called with the
	* CONTACT's variable, before any rung reads it. Synthesized, so they
	* are collected in the declaration pass like every other instance -
	* never injected into the interface mid-generation (§5.3). */
	edgeTriggers() {
		return this.doc.nodes.filter((n) => n.kind === "contact" && (n.modifier === "rising" || n.modifier === "falling"));
	}
	/** Every function-block instance the diagram uses, in first-appearance
	* order - the one pass that collects declarations (§5.3). */
	instanceDeclarations() {
		const seen = /* @__PURE__ */ new Set();
		const out = [];
		for (const node of this.doc.nodes) {
			if (node.kind !== "block" || !node.instance) continue;
			if (lookupBlock(this.catalog, node.type)?.class !== "fb") continue;
			const key = node.instance.toUpperCase();
			if (seen.has(key)) continue;
			seen.add(key);
			out.push(`${node.instance} : ${node.type};`);
		}
		for (const contact of this.edgeTriggers()) out.push(`${edgeInstanceName(contact)} : ${contact.modifier === "rising" ? "R_TRIG" : "F_TRIG"};`);
		return out;
	}
};
/** Diagram → ST. Throws FbdDocError listing every ERROR diagnostic when the
* document isn't generatable; warnings (feedback loops, observable ties,
* dead blocks) do not block generation - they are the Problems tab's job,
* exactly like the SFC generator. */
function generateFbdSt(doc, catalog, ioTags = []) {
	const errors = validateFbdDocument(doc, catalog, ioTags).filter((p) => p.severity === "error");
	if (errors.length > 0) throw new FbdDocError(`diagram "${doc.pou}" has ${errors.length} error${errors.length > 1 ? "s" : ""}: ${errors.map((e) => e.message).join("; ")}`);
	const emitter = new Emitter(doc, catalog);
	const { order } = orderFbdSinks(doc, catalog);
	const keyword = pouKeyword(doc.pouType);
	const lines = [pouHeader(doc), doc.declarations.trimEnd()];
	const instances = emitter.instanceDeclarations();
	if (instances.length > 0) lines.push("VAR", ...instances.map((d) => `    ${d}`), "END_VAR");
	lines.push("");
	for (const contact of emitter.edgeTriggers()) lines.push(`${edgeInstanceName(contact)}(CLK := ${contactTest(contact)});`);
	for (const id of order) lines.push(emitter.statement(id));
	lines.push("", `END_${keyword}`);
	return lines.join("\n").replace(/\n{3,}/g, "\n\n") + "\n";
}
//#endregion
//#region src/lib/graphical/lblk-generate.ts
var ATOMIC = 0;
var POWER = 1;
var UNARY = 2;
var MULTIPLY = 3;
var ADD = 4;
var RELATIONAL = 5;
var EQUALITY = 6;
var AND = 7;
var OR = 9;
var BOOL = {
	kind: "bool",
	type: "BOOL"
};
var UNKNOWN = { kind: "unknown" };
var INTEGERS = /* @__PURE__ */ new Set([
	"SINT",
	"INT",
	"DINT",
	"LINT",
	"USINT",
	"UINT",
	"UDINT",
	"ULINT"
]);
function typeNamed(type) {
	const t = type.trim().toUpperCase();
	if (!t) return UNKNOWN;
	if (t === "BOOL") return BOOL;
	if (INTEGERS.has(t)) return {
		kind: "int",
		type: t
	};
	if (t === "REAL" || t === "LREAL") return {
		kind: "real",
		type: t
	};
	if (t === "TIME") return {
		kind: "time",
		type: t
	};
	return {
		kind: "other",
		type: t
	};
}
/** A type in plain words, for a message. */
function describe(t) {
	if (t.kind === "bool") return "a yes/no (BOOL)";
	if (t.kind === "int") return t.literal ? "a whole number" : `a whole number (${t.type})`;
	if (t.kind === "real") return t.literal ? "a number with a point" : `a number with a point (${t.type})`;
	if (t.kind === "time") return "a time (TIME)";
	return t.type ?? "something of unknown type";
}
var isNumber = (t) => t.kind === "int" || t.kind === "real";
var isLoose = (t) => t.kind === "unknown" || t.kind === "other";
/** The one type two operands share, or null when they have none: a literal
* takes the other side's; two different types do not meet (matiec refuses
* `INT + DINT`, measured). */
function unify(a, b) {
	if (isLoose(a)) return b;
	if (isLoose(b)) return a;
	if (a.literal && b.literal) return a.kind === b.kind ? a : isNumber(a) && isNumber(b) ? {
		kind: "real",
		literal: true
	} : null;
	if (a.literal) return fits(a, b) ? b : null;
	if (b.literal) return fits(b, a) ? a : null;
	return a.kind === b.kind && a.type === b.type ? a : null;
}
/** A number written on a block, going where another number goes: if it
* does not fit, the number block itself says why, more exactly than the
* block it is plugged into could. */
var saysItself = (value, target) => !!value.literal && isNumber(value) && isNumber(target);
/** Can a value of type `value` go where `target` is wanted? */
function fits(value, target) {
	if (isLoose(value) || isLoose(target)) return true;
	if (value.literal) {
		if (target.kind === "real") return isNumber(value);
		return value.kind === target.kind;
	}
	return value.kind === target.kind && value.type === target.type;
}
var fold = (s) => s.trim().toUpperCase();
/** The program's own declarations, then the names the build declares for
* it, then the outputs of the function blocks it places (`Motor_1.run`) -
* one list, which the block editor's drop-downs show and the reader checks
* against, so the two cannot disagree. */
function lblkNames(doc, context = {}) {
	const out = /* @__PURE__ */ new Map();
	const add = (n) => {
		if (n.name && !out.has(fold(n.name))) out.set(fold(n.name), n);
	};
	const decl = parseDeclarations(doc.declarations);
	for (const row of decl.rows) {
		const constant = decl.blocks[row.block]?.qualifiers.some((q) => fold(q) === "CONSTANT");
		for (const name of row.name.split(",")) add({
			name: name.trim(),
			type: row.type.trim(),
			writable: !constant
		});
	}
	for (const d of context.declared ?? []) add(typeof d === "string" ? {
		name: d.trim(),
		type: "",
		writable: true
	} : d);
	const pous = new Map((context.pous ?? []).map((p) => [fold(p.name), p]));
	for (const block of allBlocks(doc)) {
		if (block.type !== "plc_function_block") continue;
		const instance = field(block, "INSTANCE");
		const pou = pous.get(fold(String(block.extraState?.pou ?? "")));
		if (typeof instance !== "string" || !pou) continue;
		for (const o of pou.outputs) add({
			name: `${instance}.${o.name}`,
			type: o.type,
			writable: false
		});
	}
	return [...out.values()];
}
/** Every block in the document, top stacks and everything plugged in. */
function allBlocks(doc) {
	const out = [];
	const visit = (b) => {
		if (!b) return;
		out.push(b);
		for (const c of Object.values(b.inputs ?? {})) {
			visit(plugged(c));
			if (c?.block && c.shadow) visit(c.shadow);
		}
		visit(plugged(b.next));
	};
	for (const top of doc.workspace.blocks?.blocks ?? []) if (top && typeof top === "object") visit(top);
	return out;
}
/** What each block is called in a message - the words on the block, not
* its type name. */
var BLOCK_WORDS = {
	controls_if: "\"if\"",
	controls_repeat: "\"repeat\"",
	plc_set: "\"set\"",
	plc_turn: "\"turn\"",
	plc_get: "variable",
	logic_compare: "compare",
	logic_operation: "\"and / or\"",
	logic_negate: "\"not\"",
	logic_boolean: "\"true / false\"",
	math_number: "number",
	math_arithmetic: "arithmetic",
	math_modulo: "\"remainder\"",
	math_constrain: "\"constrain\"",
	plc_on_delay: "\"has been on for\"",
	plc_off_delay: "\"stays on after\"",
	plc_pulse: "\"pulse\"",
	plc_edge: "\"turns on / off\"",
	plc_count_up: "\"count\"",
	plc_count_down: "\"count down\"",
	plc_fb_output: "\"of\""
};
/** A table's own entry for a key out of the JSON - never one it inherits:
* a block whose type is "toString" is an unknown block, not a function. */
function entry(table, key) {
	return typeof key === "string" && Object.hasOwn(table, key) ? table[key] : void 0;
}
function blockWord(block) {
	if (block.type === "plc_function" || block.type === "plc_function_block") return `"${String(block.extraState?.pou ?? "?")}"`;
	return entry(BLOCK_WORDS, block.type) ?? JSON.stringify(block.type);
}
function report(walk, severity, message, block) {
	walk.diagnostics.push(typeof block?.id === "string" ? {
		severity,
		message,
		block: block.id
	} : {
		severity,
		message
	});
}
var error = (walk, message, block) => report(walk, "error", message, block);
/** A block switched off in the editor does not run - Blockly's own
* generators skip it too. */
function isDisabled(block) {
	return Array.isArray(block.disabledReasons) && block.disabledReasons.length > 0 || block.enabled === false;
}
/** What is plugged into a connection: the block, else its shadow. */
function plugged(connection) {
	if (typeof connection !== "object" || connection === null) return null;
	const block = connection.block ?? connection.shadow;
	return typeof block === "object" && block !== null ? block : null;
}
function field(block, name) {
	return typeof block.fields === "object" && block.fields !== null ? block.fields[name] : void 0;
}
/** The live block in an input - none when it is empty or switched off. */
function child(block, name) {
	const c = plugged(block.inputs?.[name]);
	return c && !isDisabled(c) ? c : null;
}
function wrap([code, order], needs) {
	return needs(order) ? `(${code})` : code;
}
var SIDES = [["A", "left slot"], ["B", "right slot"]];
/** "remainder of … ÷ …" - Blockly's own input names. */
var DIVISION = [["DIVIDEND", "left slot"], ["DIVISOR", "right slot"]];
/** "constrain … low … high …" - Blockly's own input names. */
var BOUNDS = [
	["VALUE", "first slot"],
	["LOW", "\"low\" slot"],
	["HIGH", "\"high\" slot"]
];
/** The types of the blocks in these slots, and the one they share - null
* when two of them have none. */
function meet(walk, block, slots) {
	const types = slots.map(([name]) => infer(walk, child(block, name)));
	let shared = UNKNOWN;
	for (const t of types) shared = shared && unify(shared, t);
	return {
		types,
		shared
	};
}
function infer(walk, block) {
	if (!block) return UNKNOWN;
	switch (block.type) {
		case "plc_get": {
			const name = field(block, "NAME");
			const known = typeof name === "string" ? walk.names.get(fold(name)) : void 0;
			return known ? typeNamed(known.type) : UNKNOWN;
		}
		case "math_number": {
			const text = stNumber(field(block, "NUM"));
			if (text === null) return UNKNOWN;
			return {
				kind: /[.E]/.test(text) ? "real" : "int",
				literal: true
			};
		}
		case "math_arithmetic":
			if (field(block, "OP") === "POWER") return {
				kind: "real",
				literal: true
			};
			return meet(walk, block, SIDES).shared ?? UNKNOWN;
		case "math_modulo": return meet(walk, block, DIVISION).shared ?? UNKNOWN;
		case "math_constrain": return meet(walk, block, BOUNDS).shared ?? UNKNOWN;
		case "plc_count_up":
		case "plc_count_down": return {
			kind: "int",
			type: "INT"
		};
		case "plc_function": {
			const pou = walk.pous.get(fold(String(block.extraState?.pou ?? "")));
			return pou?.returnType ? typeNamed(pou.returnType) : UNKNOWN;
		}
		case "plc_fb_output": {
			const output = walk.pous.get(fold(String(block.extraState?.pou ?? "")))?.outputs.find((o) => fold(o.name) === fold(String(field(block, "OUTPUT"))));
			return output ? typeNamed(output.type) : UNKNOWN;
		}
		case "logic_boolean":
		case "logic_compare":
		case "logic_operation":
		case "logic_negate":
		case "plc_on_delay":
		case "plc_off_delay":
		case "plc_pulse":
		case "plc_edge": return BOOL;
	}
	return UNKNOWN;
}
/** The expression in a block's input, written as `want` wants it - or a
* placeholder after reporting the slot empty: the walk goes on, so every
* problem in the program is reported at once. */
function input(walk, block, name, slot, want = UNKNOWN) {
	const c = child(block, name);
	if (!c) {
		error(walk, `the ${blockWord(block)} block has nothing in its ${slot} - put a block there`, block);
		return [
			"?",
			ATOMIC,
			UNKNOWN
		];
	}
	return expression(walk, c, want);
}
/** An input that must be a yes/no - an "if", an "and", a timer's start. */
function condition(walk, block, name, slot) {
	const c = child(block, name);
	const t = infer(walk, c);
	if (c && !isLoose(t) && t.kind !== "bool") error(walk, `the ${blockWord(block)} block needs a yes/no in its ${slot} - this is ${describe(t)}`, block);
	return input(walk, block, name, slot, BOOL);
}
/** A number as ST writes it. JavaScript prints `1e-7` and `1e+21`, which
* ST does not read: its REAL literal needs a point with digits on both
* sides of it, so those become `1.0E-7` and `1.0E+21` (matiec, measured). */
function stNumber(value) {
	const n = typeof value === "number" ? value : typeof value === "string" && value.trim() !== "" ? Number(value) : NaN;
	if (!Number.isFinite(n)) return null;
	const text = String(n);
	const exponent = text.indexOf("e");
	if (exponent < 0) return text;
	const mantissa = text.slice(0, exponent);
	return `${mantissa.includes(".") ? mantissa : `${mantissa}.0`}E${text.slice(exponent + 1)}`;
}
/** `42` as a REAL is `42.0` - matiec refuses a whole-number literal where
* a REAL goes (measured: `r := 42` is "Incompatible data types"). */
function asReal(text) {
	return /[.E]/.test(text) ? text : `${text}.0`;
}
/** A variable's name from a block's NAME field: a name the program has. */
function variable(walk, block, mustWrite) {
	const name = field(block, "NAME");
	if (typeof name !== "string" || name.trim() === "") {
		error(walk, `the ${blockWord(block)} block has no variable chosen`, block);
		return null;
	}
	const trimmed = name.trim();
	const bad = trimmed.split(".").find((part) => !isValidIecIdentifier(part));
	if (bad !== void 0) {
		error(walk, `${JSON.stringify(trimmed)} ${identifierProblem(bad)}`, block);
		return null;
	}
	walk.used.push(trimmed);
	const known = walk.names.get(fold(trimmed));
	if (!known) {
		error(walk, `"${trimmed}" is not declared - add it to the declarations, map it as an I/O channel, or add it to Global variables`, block);
		return null;
	}
	if (mustWrite && !known.writable) error(walk, `"${trimmed}" can only be read - ${trimmed.includes(".") ? "it is what a function block gives back" : "it is an input, or a constant"}`, block);
	return {
		...known,
		name: trimmed
	};
}
function operator(walk, block, table) {
	const op = field(block, "OP");
	const found = entry(table, op);
	if (!found) error(walk, `the ${blockWord(block)} block has an unknown OP ${JSON.stringify(op)}`, block);
	return found ?? null;
}
var COMPARE = {
	EQ: ["=", EQUALITY],
	NEQ: ["<>", EQUALITY],
	LT: ["<", RELATIONAL],
	LTE: ["<=", RELATIONAL],
	GT: [">", RELATIONAL],
	GTE: [">=", RELATIONAL]
};
var LOGIC = {
	AND: ["AND", AND],
	OR: ["OR", OR]
};
var ARITHMETIC = {
	ADD: ["+", ADD],
	MINUS: ["-", ADD],
	MULTIPLY: ["*", MULTIPLY],
	DIVIDE: ["/", MULTIPLY],
	POWER: ["**", POWER]
};
/** `A op B`, both written as the type they share. Left to right, as IEC
* groups them: an equal left child needs no parentheses, an equal right
* one does - `a - (b - c)` is not `a - b - c`. */
function binary(walk, block, [op, order], shared, result, [[a, aSlot], [b, bSlot]] = SIDES) {
	const left = input(walk, block, a, aSlot, shared);
	const right = input(walk, block, b, bSlot, shared);
	return [
		`${wrap(left, (o) => o > order)} ${op} ${wrap(right, (o) => o >= order)}`,
		order,
		result
	];
}
/** The type the values in a block's slots meet at - both sides of a
* compare, say, or all three of a "constrain" - or an error naming two
* that do not. */
function operands(walk, block, want, slots = SIDES) {
	const { types, shared } = meet(walk, block, slots);
	if (!shared) {
		const [a, b] = types.flatMap((x, i) => types.slice(i + 1).map((y) => [x, y])).find(([x, y]) => !unify(x, y)) ?? types;
		const [one, other] = slots.length === 2 ? ["on one side", "on the other"] : ["in one slot", "in another"];
		error(walk, `the ${blockWord(block)} block has ${describe(a)} ${one} and ${describe(b)} ${other} - matiec only puts the same types together`, block);
		return UNKNOWN;
	}
	return shared.literal && isNumber(want) && fits(shared, want) ? want : shared;
}
var VALUES = {
	plc_get: (walk, block) => {
		const v = variable(walk, block, false);
		return v ? [
			v.name,
			ATOMIC,
			typeNamed(v.type)
		] : [
			"?",
			ATOMIC,
			UNKNOWN
		];
	},
	logic_boolean: (walk, block) => {
		const value = field(block, "BOOL");
		if (value !== "TRUE" && value !== "FALSE") {
			error(walk, `the "true / false" block holds ${JSON.stringify(value)}`, block);
			return [
				"?",
				ATOMIC,
				BOOL
			];
		}
		return [
			value,
			ATOMIC,
			BOOL
		];
	},
	math_number: (walk, block, want) => {
		const text = stNumber(field(block, "NUM"));
		if (text === null) {
			error(walk, `the number block holds ${JSON.stringify(field(block, "NUM"))}, which is not a number`, block);
			return [
				"?",
				ATOMIC,
				UNKNOWN
			];
		}
		const fraction = /[.E]/.test(text);
		if (want.kind === "int" && fraction) error(walk, `${text} has a point, and goes where ${describe(want)} goes`, block);
		const written = want.kind === "real" ? asReal(text) : text;
		const type = isNumber(want) ? want : {
			kind: fraction ? "real" : "int",
			literal: true
		};
		return [
			written,
			written.startsWith("-") ? UNARY : ATOMIC,
			type
		];
	},
	logic_negate: (walk, block) => {
		return [
			`NOT ${wrap(condition(walk, block, "BOOL", "slot"), (o) => o > ATOMIC)}`,
			UNARY,
			BOOL
		];
	},
	logic_operation: (walk, block) => {
		const op = operator(walk, block, LOGIC);
		if (!op) return [
			"?",
			ATOMIC,
			BOOL
		];
		const a = condition(walk, block, "A", "left slot");
		const b = condition(walk, block, "B", "right slot");
		const [word, order] = op;
		return [
			`${wrap(a, (o) => o > order)} ${word} ${wrap(b, (o) => o >= order)}`,
			order,
			BOOL
		];
	},
	logic_compare: (walk, block) => {
		const op = operator(walk, block, COMPARE);
		if (!op) return [
			"?",
			ATOMIC,
			BOOL
		];
		const shared = operands(walk, block, UNKNOWN);
		if (shared.kind === "bool" && op[1] === RELATIONAL) error(walk, "only \"=\" and \"≠\" compare two yes/no values", block);
		return binary(walk, block, op, shared, BOOL);
	},
	math_arithmetic: (walk, block, want) => {
		const op = operator(walk, block, ARITHMETIC);
		if (!op) return [
			"?",
			ATOMIC,
			UNKNOWN
		];
		if (op[0] === "**") {
			for (const side of ["A", "B"]) {
				const t = infer(walk, child(block, side));
				if (!isLoose(t) && !t.literal && t.kind !== "real") error(walk, `"^" works on numbers with a point (REAL) - this is ${describe(t)}`, block);
			}
			const real = want.kind === "real" ? want : {
				kind: "real",
				type: "REAL"
			};
			return binary(walk, block, op, real, real);
		}
		const shared = operands(walk, block, want);
		if (!isLoose(shared) && !isNumber(shared)) error(walk, `the arithmetic block works on numbers - this is ${describe(shared)}`, block);
		return binary(walk, block, op, shared, shared);
	},
	math_modulo: (walk, block, want) => {
		const shared = operands(walk, block, want.kind === "int" ? want : UNKNOWN, DIVISION);
		if (!isLoose(shared) && shared.kind !== "int") error(walk, `"remainder" works on whole numbers - this is ${describe(shared)}`, block);
		else if (shared.literal && want.kind === "real") error(walk, `the "remainder" block gives a whole number, and goes where ${describe(want)} goes`, block);
		return binary(walk, block, ["MOD", MULTIPLY], shared, shared, DIVISION);
	},
	math_constrain: (walk, block, want) => {
		const shared = operands(walk, block, want, BOUNDS);
		if (!isLoose(shared) && !isNumber(shared)) error(walk, `the "constrain" block works on numbers - this is ${describe(shared)}`, block);
		const [value, low, high] = BOUNDS.map(([name, slot]) => input(walk, block, name, slot, shared));
		return [
			`LIMIT(${low[0]}, ${value[0]}, ${high[0]})`,
			ATOMIC,
			shared
		];
	},
	plc_on_delay: (walk, block) => timer(walk, block, "TON"),
	plc_off_delay: (walk, block) => timer(walk, block, "TOF"),
	plc_pulse: (walk, block) => timer(walk, block, "TP"),
	plc_edge: (walk, block) => {
		const edge = field(block, "EDGE");
		if (edge !== "RISING" && edge !== "FALLING") {
			error(walk, `the "turns on / off" block holds ${JSON.stringify(edge)}`, block);
			return [
				"?",
				ATOMIC,
				BOOL
			];
		}
		const name = instance(walk, block, edge === "RISING" ? "R_TRIG" : "F_TRIG");
		const [clk] = condition(walk, block, "IN", "slot");
		walk.calls.push(`${name}(CLK := ${clk});`);
		return [
			`${name}.Q`,
			ATOMIC,
			BOOL
		];
	},
	plc_count_up: (walk, block) => {
		const name = instance(walk, block, "CTU");
		const args = [`CU := ${condition(walk, block, "CU", "counting slot")[0]}`];
		if (child(block, "R")) args.push(`R := ${condition(walk, block, "R", "\"back to 0\" slot")[0]}`);
		args.push(`PV := ${MAX_COUNT}`);
		walk.calls.push(`${name}(${args.join(", ")});`);
		return [
			`${name}.CV`,
			ATOMIC,
			{
				kind: "int",
				type: "INT"
			}
		];
	},
	plc_count_down: (walk, block) => {
		const name = instance(walk, block, "CTD");
		const pv = stNumber(field(block, "PV"));
		if (pv === null || /[.E-]/.test(pv)) error(walk, `the "count down" block starts from a whole number - not ${pv ?? "?"}`, block);
		const [cd] = condition(walk, block, "CD", "counting slot");
		const [ld] = condition(walk, block, "LD", "\"back to\" slot");
		walk.calls.push(`${name}(CD := ${cd}, LD := ${ld}, PV := ${pv ?? 0});`);
		return [
			`${name}.CV`,
			ATOMIC,
			{
				kind: "int",
				type: "INT"
			}
		];
	},
	plc_function: (walk, block) => {
		const pou = projectPou(walk, block, "FUNCTION");
		if (!pou) return [
			"?",
			ATOMIC,
			UNKNOWN
		];
		const args = pinArguments(walk, block, pou, true);
		return [
			`${pou.name}(${args.join(", ")})`,
			ATOMIC,
			typeNamed(pou.returnType ?? "")
		];
	},
	plc_fb_output: (walk, block) => {
		const pou = projectPou(walk, block, "FUNCTION_BLOCK");
		if (!pou) return [
			"?",
			ATOMIC,
			UNKNOWN
		];
		const output = field(block, "OUTPUT");
		const instance = field(block, "OF");
		const found = pou.outputs.find((o) => typeof output === "string" && fold(o.name) === fold(output));
		if (!found) {
			error(walk, typeof output === "string" && output ? `${pou.name} has no output "${output}" any more - choose another` : `the "of" block has no output of ${pou.name} chosen`, block);
			return [
				"?",
				ATOMIC,
				UNKNOWN
			];
		}
		if (typeof instance !== "string" || !instance.trim()) {
			error(walk, `the "of" block has no ${pou.name} chosen - place a "run ${pou.name}" block first`, block);
			return [
				"?",
				ATOMIC,
				typeNamed(found.type)
			];
		}
		const name = `${instance.trim()}.${found.name}`;
		if (!walk.names.has(fold(name))) {
			error(walk, `there is no ${pou.name} called "${instance.trim()}" here - place a "run ${pou.name}" block, or choose another`, block);
			return [
				"?",
				ATOMIC,
				typeNamed(found.type)
			];
		}
		walk.used.push(name);
		return [
			name,
			ATOMIC,
			typeNamed(found.type)
		];
	}
};
/** The largest INT - how far a count up goes. */
var MAX_COUNT = 32767;
var UNITS = {
	ms: "ms",
	s: "s",
	min: "m",
	h: "h"
};
/** A timer: its instance, called before the stack step with its start
* condition and its time; its value is whether it is on. */
function timer(walk, block, type) {
	const name = instance(walk, block, type);
	const [input] = condition(walk, block, "IN", "slot");
	const amount = field(block, "PT");
	const unit = entry(UNITS, field(block, "UNIT"));
	const text = typeof amount === "number" ? String(amount) : "";
	if (!/^\d+(\.\d+)?$/.test(text) || !unit) error(walk, `the ${blockWord(block)} block needs a time - a plain number and a unit`, block);
	walk.calls.push(`${name}(IN := ${input}, PT := T#${text || 0}${unit ?? "s"});`);
	return [
		`${name}.Q`,
		ATOMIC,
		BOOL
	];
}
/** The instance a block places: its name from the block, checked, and
* declared once. */
function instance(walk, block, type) {
	const name = field(block, "INSTANCE");
	if (typeof name !== "string" || !isValidIecIdentifier(name)) {
		error(walk, `the ${blockWord(block)} block's name ${JSON.stringify(name ?? "")} ${identifierProblem(String(name ?? ""))}`, block);
		return "?";
	}
	const key = fold(name);
	const owner = walk.owners.get(key);
	if (owner !== void 0 && owner !== block) {
		error(walk, `two blocks are both called "${name}" - each one keeps its own time or count, so each needs its own name`, block);
		return name;
	}
	if (owner === void 0) {
		if (walk.names.has(key) || key === fold(walk.pou)) error(walk, `"${name}" is already the name of a variable - the block needs another`, block);
		walk.owners.set(key, block);
		walk.declared.push({
			name,
			type
		});
	}
	return name;
}
/** The project POU a function or function-block block places. */
function projectPou(walk, block, kind) {
	const wanted = String(block.extraState?.pou ?? "");
	if (fold(wanted) === fold(walk.pou)) {
		error(walk, `"${wanted}" cannot be placed inside itself - it would contain itself forever`, block);
		return null;
	}
	const pou = walk.pous.get(fold(wanted));
	if (!pou || pou.kind !== kind) {
		error(walk, `there is no ${kind === "FUNCTION" ? "function" : "function block"} "${wanted}" in this project any more`, block);
		return null;
	}
	return pou;
}
/** `pin := value` for each input the block has, typed by the POU's own
* declaration. A pin the POU no longer has is refused; one the block has
* not got yet is refused for a function (it must have every argument),
* and left at its last value for a function block, as IEC does. */
function pinArguments(walk, block, pou, every) {
	const params = new Map(pou.inputs.map((p) => [fold(p.name), p]));
	const own = Array.isArray(block.extraState?.inputs) ? block.extraState.inputs.map(String) : [];
	for (const pin of own) if (!params.has(fold(pin))) error(walk, `${pou.name} has no input "${pin}" any more - take it out, or place a new ${pou.name} block`, block);
	const args = [];
	for (const p of pou.inputs) {
		if (!own.some((pin) => fold(pin) === fold(p.name))) {
			if (every) error(walk, `${pou.name} has a new input "${p.name}" this block has not - place a new ${pou.name} block`, block);
			continue;
		}
		const c = child(block, p.name);
		if (!c) {
			if (every) error(walk, `the "${pou.name}" block has nothing in its "${p.name}" slot - put a block there`, block);
			continue;
		}
		const want = typeNamed(p.type);
		const got = infer(walk, c);
		if (!fits(got, want) && !saysItself(got, want)) error(walk, `"${p.name}" of ${pou.name} takes ${describe(want)} - this is ${describe(got)}`, block);
		args.push(`${p.name} := ${expression(walk, c, want)[0]}`);
	}
	return args;
}
function expression(walk, block, want = UNKNOWN) {
	const write = entry(VALUES, block.type);
	if (write) return write(walk, block, want);
	if (entry(STATEMENTS, block.type)) error(walk, `the ${blockWord(block)} block does something, and has no value to plug in`, block);
	else unknownBlock(walk, block);
	return [
		"?",
		ATOMIC,
		UNKNOWN
	];
}
var INDENT = "    ";
/** The statements in a stack, top to bottom, from its first block on. A
* step at the top of a stack gets the instance calls its blocks made
* emitted just before it; a step inside another's slot leaves them to the
* step it is in. */
function stack(walk, first, top) {
	const lines = [];
	for (let block = first; block; block = plugged(block.next)) {
		if (isDisabled(block)) continue;
		if (!top) {
			lines.push(...statement(walk, block));
			continue;
		}
		walk.calls = [];
		const body = statement(walk, block);
		lines.push(...walk.calls, ...body);
	}
	return lines;
}
/** A slot holding statements: one that must not be empty, since matiec
* refuses an empty branch ("no statement defined after 'THEN'", and the
* same after 'DO', measured) and ST has no empty statement. */
function body(walk, block, name, slot) {
	const lines = stack(walk, plugged(block.inputs?.[name]), false);
	if (lines.length === 0) error(walk, `the ${blockWord(block)} block has nothing to do ${slot} - put a block there`, block);
	return lines.map((l) => INDENT + l);
}
var MAX_REPEAT = 32767;
var STATEMENTS = {
	plc_set: (walk, block) => {
		const v = variable(walk, block, true);
		const want = v ? typeNamed(v.type) : UNKNOWN;
		const c = child(block, "VALUE");
		const got = infer(walk, c);
		if (v && c && !fits(got, want) && !saysItself(got, want)) error(walk, `"${v.name}" is ${describe(want)} - the block in "to" is ${describe(got)}`, block);
		const [value] = input(walk, block, "VALUE", "\"to\" slot", want);
		return [`${v?.name ?? "?"} := ${value};`];
	},
	plc_turn: (walk, block) => {
		const v = variable(walk, block, true);
		if (v && !isLoose(typeNamed(v.type)) && typeNamed(v.type).kind !== "bool") error(walk, `only a yes/no turns on and off - "${v.name}" is ${describe(typeNamed(v.type))}`, block);
		const state = field(block, "STATE");
		if (state !== "TRUE" && state !== "FALSE") error(walk, `the "turn" block holds ${JSON.stringify(state)}`, block);
		return [`${v?.name ?? "?"} := ${state === "FALSE" ? "FALSE" : "TRUE"};`];
	},
	controls_if: (walk, block) => {
		const extra = typeof block.extraState === "object" && block.extraState !== null ? block.extraState : {};
		const elseIfs = Number.isInteger(extra.elseIfCount) ? Math.max(0, extra.elseIfCount) : 0;
		const lines = [];
		for (let i = 0; i <= elseIfs; i++) {
			const label = i === 0 ? "\"if\" slot" : `"else if" slot ${i}`;
			const [test] = condition(walk, block, `IF${i}`, label);
			const then = body(walk, block, `DO${i}`, `after its ${label}`);
			lines.push(`${i === 0 ? "IF" : "ELSIF"} ${test} THEN`, ...then);
		}
		if (extra.hasElse === true) {
			const otherwise = stack(walk, plugged(block.inputs?.ELSE), false);
			if (otherwise.length > 0) lines.push("ELSE", ...otherwise.map((l) => INDENT + l));
		}
		lines.push("END_IF;");
		return lines;
	},
	controls_repeat: (walk, block) => {
		const times = stNumber(field(block, "TIMES"));
		const n = times === null ? NaN : Number(times);
		if (!Number.isInteger(n) || n < 0 || n > MAX_REPEAT) error(walk, `the "repeat" block repeats a whole number of times, 0 to ${MAX_REPEAT} - not ${times ?? "?"}`, block);
		walk.loopDepth++;
		const counter = loopCounter(walk);
		const lines = body(walk, block, "DO", "inside it");
		walk.loopDepth--;
		return [
			`FOR ${counter} := 1 TO ${Number.isInteger(n) ? n : 0} DO`,
			...lines,
			"END_FOR;"
		];
	},
	plc_function_block: (walk, block) => {
		const pou = projectPou(walk, block, "FUNCTION_BLOCK");
		if (!pou) return [];
		return [`${instance(walk, block, pou.name)}(${pinArguments(walk, block, pou, false).join(", ")});`];
	}
};
/** The counter a "repeat" counts with: one per depth of nesting - two
* loops side by side never run at once, so they share it - named so it
* meets nothing the program has. */
function loopCounter(walk) {
	for (let k = 1;; k++) {
		const name = k === 1 ? `loop${walk.loopDepth}` : `loop${walk.loopDepth}_${k}`;
		const key = fold(name);
		if (walk.declared.some((d) => fold(d.name) === key && d.type === "INT")) return name;
		if (walk.names.has(key) || walk.owners.has(key) || walk.declared.some((d) => fold(d.name) === key)) continue;
		walk.declared.push({
			name,
			type: "INT"
		});
		return name;
	}
}
function statement(walk, block) {
	const write = entry(STATEMENTS, block.type);
	if (write) return write(walk, block);
	if (entry(VALUES, block.type)) error(walk, `the ${blockWord(block)} block has a value, and has to go into another block's slot`, block);
	else unknownBlock(walk, block);
	return [];
}
/** Blockly's own blocks a scan has no place for (§4), and where each
* belongs instead. A program outside the scan, where they could go, is
* not built yet (§4a). */
var REFUSED = [
	[/^controls_whileUntil$/, "\"repeat while / until\" has no known end, and a scan must end - use \"if\", or \"repeat N times\". A loop like it belongs in a program outside the scan (not built yet)."],
	[/^(controls_repeat_ext|controls_for)$/, "this loop is not offered - use \"repeat N times\", with the number written on the block"],
	[/^(controls_forEach|lists_.*|text.*|math_on_list)$/, "lists and text grow as a program runs, and a scan cannot make room - they belong in a program outside the scan (not built yet)"],
	[/^math_random_/, "there are no random numbers inside the scan (IEC has no such function)"],
	[/^variables_/, "Blockly's own variables have no type - use the variable blocks from the Variables group"],
	[/^procedures_/, "functions drawn in blocks are not offered - write a function block in another language, and it appears under Project blocks"]
];
function unknownBlock(walk, block) {
	if (typeof block.type !== "string") {
		error(walk, "a block with no type", block);
		return;
	}
	const refused = REFUSED.find(([pattern]) => pattern.test(block.type));
	error(walk, refused ? `the "${block.type}" block cannot run inside the scan: ${refused[1]}` : `unknown block "${block.type}" - the Blockly reader does not know it`, block);
}
[...Object.keys(STATEMENTS), ...Object.keys(VALUES)].sort();
/** Loose stacks run top to bottom as drawn: Blockly's own
* `getTopBlocks(true)` order, which reads down a page tilted 3 degrees, so
* that of two stacks at nearly one height the left one runs first. */
var SCAN_SLOPE = Math.sin(3 * Math.PI / 180);
function position(block) {
	const x = typeof block.x === "number" ? block.x : 0;
	return (typeof block.y === "number" ? block.y : 0) + SCAN_SLOPE * x;
}
function transcribe(doc, context) {
	const declared = [...context.declared ?? []];
	const names = new Map(lblkNames(doc, {
		...context,
		declared
	}).map((n) => [fold(n.name), n]));
	const tags = new Set(declared.map((d) => fold(typeof d === "string" ? d : d.name)));
	const walk = {
		names,
		pous: new Map((context.pous ?? []).map((p) => [fold(p.name), p])),
		pou: doc.pou,
		used: [],
		diagnostics: [],
		calls: [],
		declared: [],
		owners: /* @__PURE__ */ new Map(),
		loopDepth: 0
	};
	if (!isValidIecIdentifier(doc.pou)) error(walk, `POU name ${JSON.stringify(doc.pou)} ${identifierProblem(doc.pou)}`);
	const tops = (doc.workspace.blocks?.blocks ?? []).filter((b) => typeof b === "object" && b !== null).map((block, index) => ({
		block,
		index
	})).sort((a, b) => position(a.block) - position(b.block) || a.index - b.index).map(({ block }) => block);
	const lines = [];
	for (const top of tops) {
		if (entry(VALUES, top.type)) {
			if (!isDisabled(top)) report(walk, "warning", `a loose ${blockWord(top)} block is not plugged into anything - it does nothing`, top);
			continue;
		}
		const stackLines = stack(walk, top, true);
		if (stackLines.length === 0) continue;
		if (lines.length > 0) lines.push("");
		lines.push(...stackLines);
	}
	if (lines.length === 0 && walk.diagnostics.every((d) => d.severity !== "error")) error(walk, "there are no blocks to run yet - put a block in, e.g. \"set … to\"");
	if (!doc.declarations.trim() && walk.declared.length === 0 && !walk.used.some((name) => tags.has(fold(name)))) error(walk, `the ${doc.pouType === "function_block" ? "function block" : "program"} has no variable declarations - matiec requires at least one VAR block declaring a variable. Declare one, or use a mapped I/O tag or a global variable (the build declares those for you).`);
	if (blockMixesLocated(doc.declarations)) error(walk, "a VAR block mixes located declarations (AT %IX0.0) with plain ones - matiec refuses that. Put the plain declarations in their own VAR ... END_VAR block.");
	const clash = localVars(doc.declarations).find((v) => fold(v) === fold(doc.pou));
	if (clash) error(walk, `${JSON.stringify(clash)} is also the name of this POU - matiec refuses that. Rename one of them.`);
	return {
		body: lines,
		declared: walk.declared,
		diagnostics: walk.diagnostics
	};
}
/** Generate the ST program for a document. Throws LblkDocError when the
* blocks have ERRORS (warnings generate fine) - a broken program must not
* reach matiec as mystery text. */
function generateLblkSt(doc, context = {}) {
	const { body, declared, diagnostics } = transcribe(doc, context);
	const errors = diagnostics.filter((d) => d.severity === "error");
	if (errors.length > 0) throw new LblkDocError(`${doc.pouType === "function_block" ? "Function block" : "Block program"} "${doc.pou}" has errors: ${errors.map((e) => e.message).join("; ")}`);
	const lines = [pouHeader(doc)];
	const decls = doc.declarations.trim();
	if (decls) lines.push(decls);
	if (declared.length > 0) lines.push("VAR", ...declared.map((d) => `${INDENT}${d.name} : ${d.type};`), "END_VAR");
	lines.push("", ...body, "", `END_${pouKeyword(doc.pouType)}`);
	return lines.join("\n") + "\n";
}
/** The build-payload name for a block program's generated ST:
* `Main.lblk` → `Main.lblk.st`, suffixed like a chart's so it cannot
* collide with a hand-written `Main.st`. */
function generatedLblkStName(lblkFileName) {
	return `${lblkFileName}.st`;
}
//#endregion
//#region src/lib/project/build-files.ts
/** The POUs the project's DIAGRAMS declare - a document whose `pouType` is
* `function_block` is a library block other diagrams place, and the
* palette IS how it gets placed (spec/libraries.md §3, §4c).
*
* Its pins come from the diagram's own declarations text, read by the same
* `extractPous` that reads an ST library (§5 D5(a)): a drawn function
* block and a written one reach the palette by one path, so they cannot
* disagree about what a VAR_INPUT is.
*
* The DECLARATION is what gets read, never the generated body - the
* catalog is what a body is generated against, so the other order does not
* terminate (pou-declaration.ts). A document that doesn't parse declares
* nothing, which is the state every diagram passes through while it is
* being drawn.
*
* A `program` document contributes nothing: a PROGRAM cannot be placed in
* a diagram, and it keeps its task instance and its "not scheduled" chip. */
function diagramPous(files) {
	return files.flatMap(diagramPousOf);
}
/** One file's share of `diagramPous`. Remembered for the file's text
* (file-memo.ts): it is read from the document alone, and it is asked of
* every diagram in the project on every keystroke - twice in one build
* payload, for the catalog and for the block programs' context. */
var diagramPousOf = memoPerFile((file) => {
	const kind = fileKind(file.name);
	if (kind !== "sfc" && kind !== "fbd" && kind !== "ld" && kind !== "lblk") return [];
	let doc;
	try {
		doc = kind === "sfc" ? parseSfcDocument(file.content) : kind === "lblk" ? parseLblkDocument(file.content) : parseFbdDocument(file.content);
	} catch {
		return [];
	}
	if (doc.pouType === "program") return [];
	return extractPous([{
		name: `${file.name}.st`,
		content: pouDeclarationSt(doc)
	}]).map((pou) => ({
		...pou,
		file: file.name
	}));
});
/** Every POU this project declares, written or drawn - what the editor
* completes on and what the palette offers. */
function projectPous(files) {
	return [...extractPous(files), ...diagramPous(files)];
}
/** The block catalog a diagram is generated against: the built-in
* operators and standard blocks, plus this project's own POUs. Built from
* the SAME `extractPous` the editor's completions use, so the palette a
* user picks from and the catalog the generator validates against can
* never drift apart. */
function projectFbdCatalog(files) {
	return extendFbdCatalog(builtinFbdCatalog(), projectPous(files));
}
/** ONE graphical document → the ST POU that reaches matiec, or null when
* the file is not a diagram (an `.st`, `io_map.json`) and travels as
* itself.
*
* `buildPayload` maps this over the project and the editor's "Generated
* ST" view calls it for one file, which is the whole point of it being a
* function: a preview produced by a second code path would be a second
* generator, and spec/graphical-languages.md §12 is about not having one
* of those. */
function generatedStFile(file, catalog, ioTags, blocks = { declared: ioTags }) {
	const kind = fileKind(file.name);
	if (kind === "sfc") return {
		name: generatedStName(file.name),
		content: generateSfcSt(parseSfcDocument(file.content), ioTags)
	};
	if (kind === "fbd" || kind === "ld") return {
		name: generatedFbdStName(file.name),
		content: generateFbdSt(parseFbdDocument(file.content), catalog, ioTags)
	};
	if (kind === "lblk") return {
		name: generatedLblkStName(file.name),
		content: generateLblkSt(parseLblkDocument(file.content), blocks)
	};
	return null;
}
/** What a block program in this project is read against: the names the
* build declares for it, typed, and the project's own functions and
* function blocks - the same `projectPous` the palette and the catalog
* come from. */
function lblkContext(files) {
	return {
		declared: declaredForYouTyped(files),
		pous: projectPous(files)
	};
}
/** The name a document's generated POU takes in the build payload -
* `Main.ld` → `Main.ld.st`. Null for a file that is not a diagram. */
function generatedNameFor(fileName) {
	const kind = fileKind(fileName);
	if (kind === "sfc") return generatedStName(fileName);
	if (kind === "fbd" || kind === "ld") return generatedFbdStName(fileName);
	if (kind === "lblk") return generatedLblkStName(fileName);
	return null;
}
/** The ST last generated for each document, with what it was generated
* from - see `buildPayload`. One a file name, so no history of a diagram
* being drawn is kept. */
var generated = /* @__PURE__ */ new Map();
/** Deterministic for a given (files, controller, config) - the freshness
* comparison depends on that. Throws (SfcDocError / FbdDocError) when a
* document is invalid; the build path surfaces it as the build error, the
* freshness check treats it as "not fresh". */
function buildPayload(projectFiles, controller, config, version) {
	const files = projectFiles.filter((f) => !isScreenFileName(f.name) && !isPictureFileName(f.name) && !isSideFile(f.name));
	const duplicates = duplicatePouFiles(files);
	if (duplicates.size > 0) {
		const [name, { pou, first }] = [...duplicates][0];
		throw new Error(`${name} and ${first} both declare PROGRAM ${pou}. Rename one of them - two POUs cannot share a name in one project.`);
	}
	const catalog = projectFbdCatalog(files);
	const ioTags = declaredForYou(files);
	const blocks = lblkContext(files);
	const against = JSON.stringify([
		blocks.pous,
		ioTags,
		blocks.declared
	]);
	const out = declarationOrder(files.map((f) => {
		if (generatedNameFor(f.name) === null) return f;
		const had = generated.get(f.name);
		if (had && had.content === f.content && had.against === against) return {
			name: had.name,
			content: had.st
		};
		const made = generatedStFile(f, catalog, ioTags, blocks) ?? f;
		if (generated.size >= 1e3) generated.clear();
		generated.set(f.name, {
			content: f.content,
			against,
			name: made.name,
			st: made.content
		});
		return made;
	}));
	if (!config) return out;
	return [...out, {
		name: "wasmplc.json",
		content: projectJsonContent(controller, config, version)
	}];
}
/** Splits a raw wasmplc.json into the two arguments buildPayload takes.
* Tolerates a bare config object (no envelope), the same shape
* wasmplc-build's --config accepts. */
function parseProjectJson(content) {
	const raw = JSON.parse(content);
	if (raw.schema === "wasmplc.project/v0" || "config" in raw || "controller" in raw) return {
		controller: raw.controller ?? null,
		config: raw.config ?? null,
		version: raw.version ?? null
	};
	return {
		controller: null,
		config: raw,
		version: null
	};
}
/** The whole point: project files in, build payload out - the SAME
* transformation MenuBar sends and StatusBar compares freshness against.
* Throws SfcDocError/FbdDocError with a readable message when a document
* is invalid, exactly as the browser build does. */
function generateProject(input) {
	const { controller, config, version } = input.projectJson ? parseProjectJson(input.projectJson) : {
		controller: null,
		config: null,
		version: null
	};
	const files = buildPayload(input.files, controller, config, version);
	const generated = [];
	for (const source of input.files) {
		const output = generatedNameFor(source.name);
		if (output) generated.push({
			source: source.name,
			output
		});
	}
	return {
		files,
		generated
	};
}
//#endregion
//#region src/lib/project/headless-cli.ts
var EXIT_USAGE = 1;
var EXIT_DOCUMENT = 2;
function readProject(dir) {
	const entries = readdirSync(dir, { withFileTypes: true }).filter((e) => e.isFile()).map((e) => e.name).sort();
	const files = [];
	let projectJson = null;
	for (const name of entries) {
		const content = readFileSync(join(dir, name), "utf8");
		if (name === "wasmplc.json") projectJson = content;
		else files.push({
			name,
			content
		});
	}
	return {
		files,
		projectJson
	};
}
function main(argv) {
	const args = argv.slice(2);
	let outDir = null;
	const positional = [];
	for (let i = 0; i < args.length; i++) if (args[i] === "-o" || args[i] === "--out") {
		outDir = args[++i] ?? null;
		if (outDir === null) {
			process.stderr.write("-o needs a directory\n");
			return EXIT_USAGE;
		}
	} else if (args[i] === "-h" || args[i] === "--help") {
		process.stdout.write("usage: generate.mjs <project-dir> [-o <out-dir>]\n\nGenerates ST from a project's graphical documents (.sfc/.fbd/.ld)\nand block programs (.lblk),\nthe same transformation the Workbench applies before building.\nWithout -o, prints the build payload as JSON.\n");
		return 0;
	} else positional.push(args[i]);
	if (positional.length !== 1) {
		process.stderr.write("usage: generate.mjs <project-dir> [-o <out-dir>]\n");
		return EXIT_USAGE;
	}
	const dir = resolve(positional[0]);
	try {
		if (!statSync(dir).isDirectory()) {
			process.stderr.write(`${dir} is not a directory\n`);
			return EXIT_USAGE;
		}
	} catch {
		process.stderr.write(`${dir} does not exist\n`);
		return EXIT_USAGE;
	}
	let result;
	try {
		result = generateProject(readProject(dir));
	} catch (e) {
		process.stderr.write(`${e instanceof Error ? e.message : String(e)}\n`);
		return EXIT_DOCUMENT;
	}
	if (outDir === null) {
		process.stdout.write(JSON.stringify({
			files: result.files,
			generated: result.generated
		}));
		return 0;
	}
	mkdirSync(outDir, { recursive: true });
	for (const f of result.files) writeFileSync(join(outDir, f.name), f.content);
	return 0;
}
process.exit(main(process.argv));
//#endregion
