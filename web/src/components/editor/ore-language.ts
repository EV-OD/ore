/**
 * Ore for Monaco: tokens, brackets, comments, snippets and keyword docs.
 * Keyword, flag and intrinsic lists are copied from the compiler
 * (src/codegen.rs: KEYWORDS, FLAGS, INTRINSICS).
 */
import type * as M from "monaco-editor";

export const KEYWORDS = [
  "reg", "let", "const", "static", "fn", "naked", "isr", "struct", "vectors", "if", "else", "while", "loop", "for",
  "in", "break", "continue", "return", "asm", "as", "import", "sp", "cmp", "test", "sizeof", "match", "repeat",
  "enum", "static_assert", "extern", "link", "once",
];
export const FLAGS = ["zero", "carry", "overflow", "negative", "below", "above", "less", "greater"];
export const INTRINSICS = [
  "outb", "outw", "outl", "inb", "inw", "inl", "irq_on", "irq_off", "wait", "barrier", "cycles", "mrs", "msr",
  "clz", "ctz", "popcount", "bswap16", "bswap32", "bswap64", "rotl", "rotr", "syscall", "atomic_add", "atomic_swap",
  "atomic_cas", "atomic_load", "atomic_store", "pause",
];
export const TYPES = ["u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64"];
export const TARGET_ATTRS = ["x86", "arm", "macos", "baremetal"];

export const KEYWORD_DOCS: Record<string, string> = {
  reg: "`reg x = 1;` a variable kept in a register. `reg x in r9` or `in @rbx` pins it.",
  let: "`let buf: [u8; 64];` a variable on the stack.",
  static: "`static counter: u64 = 0;` a global in the data section.",
  const: "`const N = 16;` a compile-time constant.",
  fn: "`fn add(a: u64, b: u64) -> u64 { return a + b; }` up to 6 parameters; `-> (T, U)` returns two values.",
  naked: "`naked fn` has no prologue or epilogue: you write all of it.",
  isr: "an interrupt service routine (bare-metal targets).",
  struct: "`struct P { x: u32, y: u32 }` C layout, or `@ offset` per field for register maps.",
  enum: "`enum Color: u8 { Red, Green = 5 }`",
  match: "`match x { 0 => ..., 1 | 2 => ..., 3..9 => ..., _ => ... }` dense cases become a jump table.",
  repeat: "`repeat n { ... }` runs the body n times.",
  for: "`for i in a..b { ... }` with `i` in a callee-saved register.",
  loop: "`loop { ... }` until `break`.",
  asm: "`asm { ... }` inline assembly for the current target.",
  import: "`import \"std/io.ore\";` pastes the file here. `import once` pastes it at most once.",
  link: "`link \"-lfoo\";` extra linker arguments (macOS and Linux targets).",
  extern: "`extern fn write(fd: u64, p: *u8, n: u64) -> i64;` a C function (macOS and Linux targets).",
  sizeof: "`sizeof(T)` size of a type in bytes.",
  static_assert: "`static_assert(cond, \"message\")` checked at compile time.",
  cmp: "`cmp a, b` sets the CPU flags; test them with `if less { ... }`.",
  test: "`test a, b` ANDs and sets the flags.",
  sp: "the stack pointer.",
};

export function registerOre(monaco: typeof M) {
  if (monaco.languages.getLanguages().some((l) => l.id === "ore")) return;
  monaco.languages.register({ id: "ore", extensions: [".ore"], aliases: ["Ore"] });
  monaco.languages.setLanguageConfiguration("ore", {
    comments: { lineComment: "//", blockComment: ["/*", "*/"] },
    brackets: [["{", "}"], ["[", "]"], ["(", ")"]],
    autoClosingPairs: [
      { open: "{", close: "}" }, { open: "[", close: "]" }, { open: "(", close: ")" },
      { open: '"', close: '"', notIn: ["string"] }, { open: "'", close: "'", notIn: ["string"] },
    ],
    surroundingPairs: [{ open: "{", close: "}" }, { open: "(", close: ")" }, { open: '"', close: '"' }],
    indentationRules: { increaseIndentPattern: /\{[^}"']*$/, decreaseIndentPattern: /^\s*\}/ },
    folding: { markers: { start: /^\s*\/\/\s*#?region\b/, end: /^\s*\/\/\s*#?endregion\b/ } },
  });
  monaco.languages.setMonarchTokensProvider("ore", {
    keywords: KEYWORDS,
    flags: FLAGS,
    intrinsics: INTRINSICS,
    types: TYPES,
    tokenizer: {
      root: [
        [/#\[[a-z_, ]+\]/, "annotation"],
        [/#(once|if|endif|define)\b/, "annotation"],
        [/@[a-z][a-z0-9]*/, "register"],
        [/\br(1[01]|[0-9])\b/, "register"],
        [/[a-zA-Z_]\w*(?=\s*\()/, { cases: { "@keywords": "keyword", "@intrinsics": "predefined", "@default": "function" } }],
        [/[a-zA-Z_]\w*/, { cases: { "@keywords": "keyword", "@types": "type", "@flags": "keyword.flag", "@default": "identifier" } }],
        { include: "@whitespace" },
        [/[{}()[\]]/, "@brackets"],
        [/0x[0-9a-fA-F_]+/, "number.hex"],
        [/0b[01_]+/, "number.binary"],
        [/\d[\d_]*/, "number"],
        [/"([^"\\]|\\.)*$/, "string.invalid"],
        [/"/, "string", "@string"],
        [/'(?:[^'\\]|\\.)'/, "string"],
        [/[=><!~?:&|+\-*/^%]+/, "operator"],
        [/[;,.]/, "delimiter"],
      ],
      string: [
        [/[^\\"]+/, "string"],
        [/\\./, "string.escape"],
        [/"/, "string", "@pop"],
      ],
      whitespace: [
        [/[ \t\r\n]+/, "white"],
        [/\/\*/, "comment", "@comment"],
        [/\/\/.*$/, "comment"],
      ],
      comment: [
        [/[^/*]+/, "comment"],
        [/\*\//, "comment", "@pop"],
        [/[/*]/, "comment"],
      ],
    },
  } as M.languages.IMonarchLanguage);
}

/** library index the server builds from std/*.ore */
export type LibFn = { name: string; signature: string; doc: string; file: string };

export function registerOreProviders(monaco: typeof M, lib: LibFn[]) {
  const S = monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet;
  const K = monaco.languages.CompletionItemKind;
  const snippets: [string, string, string][] = [
    ["main", "fn main() -> u64 {\n\t$0\n\treturn 0;\n}", "program entry point"],
    ["fn", "fn ${1:name}(${2:a: u64}) -> ${3:u64} {\n\t$0\n}", "function"],
    ["for", "for ${1:i} in ${2:0}..${3:n} {\n\t$0\n}", "counted loop"],
    ["while", "while ${1:cond} {\n\t$0\n}", "while loop"],
    ["loop", "loop {\n\t$0\n}", "loop until break"],
    ["if", "if ${1:cond} {\n\t$0\n}", "if"],
    ["ife", "if ${1:cond} {\n\t$2\n} else {\n\t$0\n}", "if / else"],
    ["match", "match ${1:x} {\n\t${2:0} => { $3 }\n\t_ => { $0 }\n}", "match with jump table"],
    ["struct", "struct ${1:Name} {\n\t${2:field}: ${3:u64},\n}", "struct"],
    ["enum", "enum ${1:Name}: u8 { ${2:A}, ${3:B} }", "enum"],
    ["import", 'import "std/${1|io,serial,thread,sync,timer,ui,gui,dom,os,pgmirror|}.ore";', "import a std module"],
    ["x86", "#[x86] { $0 }", "x86-64 only"],
    ["arm", "#[arm] { $0 }", "AArch64 only"],
  ];
  const all = [
    ...KEYWORDS.map((k) => ({ label: k, kind: K.Keyword, insertText: k, documentation: KEYWORD_DOCS[k] })),
    ...TYPES.map((t) => ({ label: t, kind: K.TypeParameter, insertText: t })),
    ...FLAGS.map((f) => ({ label: f, kind: K.EnumMember, insertText: f, detail: "CPU flag after cmp/test" })),
    ...INTRINSICS.map((i) => ({ label: i, kind: K.Function, insertText: `${i}($0)`, insertTextRules: S, detail: "intrinsic" })),
    ...lib.map((f) => ({
      label: f.name,
      kind: K.Function,
      insertText: `${f.name}($0)`,
      insertTextRules: S,
      detail: `${f.signature}  (std/${f.file})`,
      documentation: { value: f.doc || `from \`std/${f.file}\`` },
    })),
    ...snippets.map(([label, body, detail]) => ({ label, kind: K.Snippet, insertText: body, insertTextRules: S, detail })),
  ];
  const byName = new Map(lib.map((f) => [f.name, f]));
  const disposables = [
    monaco.languages.registerCompletionItemProvider("ore", {
      provideCompletionItems(model, position) {
        const w = model.getWordUntilPosition(position);
        const range = { startLineNumber: position.lineNumber, endLineNumber: position.lineNumber, startColumn: w.startColumn, endColumn: w.endColumn };
        return { suggestions: all.map((s) => ({ ...s, range })) as M.languages.CompletionItem[] };
      },
    }),
    monaco.languages.registerHoverProvider("ore", {
      provideHover(model, position) {
        const w = model.getWordAtPosition(position);
        if (!w) return null;
        const f = byName.get(w.word);
        const contents = f
          ? [{ value: "```ore\n" + f.signature + "\n```" }, { value: `${f.doc ? f.doc + "\n\n" : ""}from \`std/${f.file}\`` }]
          : KEYWORD_DOCS[w.word]
            ? [{ value: `**${w.word}**: ${KEYWORD_DOCS[w.word]}` }]
            : INTRINSICS.includes(w.word)
              ? [{ value: `**${w.word}**: compiler intrinsic, becomes one or a few instructions` }]
              : null;
        return contents && { contents, range: new monaco.Range(position.lineNumber, w.startColumn, position.lineNumber, w.endColumn) };
      },
    }),
    monaco.languages.registerSignatureHelpProvider("ore", {
      signatureHelpTriggerCharacters: ["(", ","],
      provideSignatureHelp(model, position) {
        const before = model.getValueInRange({ startLineNumber: position.lineNumber, startColumn: 1, endLineNumber: position.lineNumber, endColumn: position.column });
        let depth = 0;
        let commas = 0;
        for (let i = before.length - 1; i >= 0; i--) {
          const c = before[i];
          if (c === ")") depth++;
          else if (c === "(") {
            if (depth === 0) {
              const name = before.slice(0, i).match(/([A-Za-z_]\w*)\s*$/)?.[1];
              const f = name && byName.get(name);
              if (!f) return null;
              const params = (f.signature.match(/\((.*)\)/)?.[1] ?? "").split(",").map((p) => p.trim()).filter(Boolean);
              return {
                value: { signatures: [{ label: f.signature, documentation: f.doc, parameters: params.map((p) => ({ label: p })) }], activeSignature: 0, activeParameter: commas },
                dispose() {},
              };
            }
            depth--;
          } else if (c === "," && depth === 0) commas++;
        }
        return null;
      },
    }),
  ];
  return () => disposables.forEach((d) => d.dispose());
}
