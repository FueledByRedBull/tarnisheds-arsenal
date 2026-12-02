import assert from "node:assert/strict";
import ts from "typescript";

// A source-shape check, not a Rust parser or runtime validator. New serde features
// must be handled explicitly here; numeric ranges and String value validation
// remain the native validators' responsibility.
const tsName = name => name === "PathMode" ? "PathModeId" : name;
const camelCase = name => name.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
const snakeCase = name => name.replace(/[A-Z]/g, (letter, index) => `${index ? "_" : ""}${letter.toLowerCase()}`);
const union = values => [...new Set(values.flatMap(value => value.split(" | ")))].sort().join(" | ");

function rustType(type) {
  type = type.replace(/\s/g, "");
  if (/^(?:[ui](?:8|16|32|64|128|size)|f(?:32|64))$/.test(type)) return "number";
  if (type === "String") return "string";
  if (type === "bool") return "boolean";
  // serde's `rc` feature serializes a shared value as the value itself.
  const shared = /^Arc<(.+)>$/.exec(type);
  if (shared) return rustType(shared[1]);
  const generic = /^(Option|Vec)<(.+)>$/.exec(type);
  if (generic) {
    const inner = rustType(generic[2]);
    return generic[1] === "Option" ? union([inner, "null"]) : `Array<${inner}>`;
  }
  assert.match(type, /^(?:\w+Dto|PathMode)$/, `Unsupported Rust type: ${type}`);
  return tsName(type);
}

function rustDeclarations(source) {
  // Comments may separate attributes. Preserve quoted/raw strings so their text
  // cannot be mistaken for a comment that hides the next declaration.
  source = source.replace(/r(#{0,})"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\])'|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g, token => {
    if (!token.startsWith("//") && !token.startsWith("/*")) return token;
    assert.ok(!token.startsWith("/*") || !token.slice(2).includes("/*"), "Unsupported nested Rust block comment");
    return token.replace(/[^\r\n]/g, " ");
  });
  const declarations = new Map();
  const pattern = /((?:#\[[^\]]+\]\s*)+)pub (struct|enum) (\w+)\s*\{([^}]+)\}/g;
  for (const [, attributes, kind, name, body] of source.matchAll(pattern)) {
    const rename = kind === "struct" ? "camelCase" : "snake_case";
    assert.equal(attributes.replace(/#\[derive\([^\]]+\)\]\s*/g, "")
      .replace(`#[serde(rename_all = "${rename}")]`, "").trim(), "", `Unsupported attributes on ${name}`);
    assert.ok(attributes.includes(`#[serde(rename_all = "${rename}")]`), `Missing serde rename on ${name}`);
    if (kind === "enum") {
      const variants = body.replace(/#\[default\]/g, "").split(",").map(value => value.trim()).filter(Boolean);
      for (const variant of variants) assert.match(variant, /^\w+$/, `Unsupported enum variant: ${name}.${variant}`);
      declarations.set(tsName(name), { variants: variants.map(snakeCase).sort() });
      continue;
    }
    const fields = new Map();
    // Serde serializes private fields too; only constructors may set those.
    const remainder = body.replace(/((?:#\[[^\]]+\]\s*)*)(?:pub )?(\w+):\s*([^,]+),/g,
      (_, fieldAttributes, field, type) => {
        assert.equal(fieldAttributes.replace(/#\[serde\(default(?: = "\w+")?\)\]\s*/g, "").trim(), "",
          `Unsupported serde field attributes: ${name}.${field}`);
        assert.ok(!fields.has(camelCase(field)), `Duplicate field: ${name}.${field}`);
        fields.set(camelCase(field), rustType(type));
        return "";
      });
    assert.equal(remainder.trim(), "", `Unsupported Rust declaration: ${name}`);
    declarations.set(name, { fields });
  }
  assert.equal(declarations.size, [...source.matchAll(/\bpub (?:struct|enum)\s/g)].length,
    "Unrecognized public Rust declaration (including unsupported attributes or generics)");
  return declarations;
}

function typescriptDeclarations(source) {
  const file = ts.createSourceFile("types.ts", source, ts.ScriptTarget.Latest, true);
  // parseDiagnostics is internal to the TypeScript API but filled by createSourceFile.
  const { parseDiagnostics } = /** @type {ts.SourceFile & { parseDiagnostics: readonly ts.Diagnostic[] }} */ (file);
  assert.equal(parseDiagnostics.length, 0, "TypeScript source must parse");
  const declarations = new Map();
  // `export const NAMES = ["a", "b"] as const;` lists back `(typeof NAMES)[number]` types.
  const stringLists = new Set();
  for (const node of file.statements) {
    if (ts.isVariableStatement(node)) {
      for (const { name, initializer } of node.declarationList.declarations) {
        if (ts.isIdentifier(name) && initializer && ts.isAsExpression(initializer)
          && initializer.type.getText(file) === "const" && ts.isArrayLiteralExpression(initializer.expression)
          && initializer.expression.elements.every(ts.isStringLiteral)) stringLists.add(name.text);
      }
    }
    if (!ts.isInterfaceDeclaration(node) && !ts.isTypeAliasDeclaration(node)) continue;
    assert.ok(!declarations.has(node.name.text), `Duplicate TypeScript declaration: ${node.name.text}`);
    declarations.set(node.name.text, node);
  }
  function typeShape(node, seen = new Set()) {
    if (node.kind === ts.SyntaxKind.StringKeyword) return "string";
    if (node.kind === ts.SyntaxKind.NumberKeyword) return "number";
    if (node.kind === ts.SyntaxKind.BooleanKeyword) return "boolean";
    if (ts.isLiteralTypeNode(node)) {
      if (ts.isStringLiteral(node.literal)) return "string";
      if (ts.isNumericLiteral(node.literal)) return "number";
      if (node.literal.kind === ts.SyntaxKind.NullKeyword) return "null";
    }
    if (ts.isUnionTypeNode(node)) return union(node.types.map(type => typeShape(type, seen)));
    if (ts.isIndexedAccessTypeNode(node) && node.indexType.kind === ts.SyntaxKind.NumberKeyword) {
      const query = ts.isParenthesizedTypeNode(node.objectType) ? node.objectType.type : node.objectType;
      if (ts.isTypeQueryNode(query) && ts.isIdentifier(query.exprName) && stringLists.has(query.exprName.text)) return "string";
    }
    if (ts.isArrayTypeNode(node)) return `Array<${typeShape(node.elementType, seen)}>`;
    if (ts.isTypeReferenceNode(node) && ts.isIdentifier(node.typeName) && !node.typeArguments) {
      const name = node.typeName.text;
      const declaration = declarations.get(name);
      assert.ok(declaration && !seen.has(name), `Unknown or recursive TypeScript alias: ${name}`);
      if (ts.isInterfaceDeclaration(declaration) || name === "PathModeId" || name === "AnalysisJobKindDto") return name;
      return typeShape(declaration.type, new Set([...seen, name]));
    }
    assert.fail(`Unsupported TypeScript type: ${node.getText(file)}`);
  }
  return { declarations, typeShape };
}

// These are deliberate frontend restrictions, not a second copy of the schema.
// Exact before/after shapes ensure an exception cannot conceal later drift.
const differences = {
  "OptimizeRequestDto.standardMaxUpgrade": ["null | number", "number"],
  "OptimizeRequestDto.somberMaxUpgrade": ["null | number", "number"],
  "OptimizeRequestDto.exactUpgrade": ["boolean | null", "boolean"],
  // Left out when empty so a request without requirements keeps its identity.
  "OptimizeRequestDto.requirements": ["SearchRequirementsDto | null", "optional SearchRequirementsDto"],
  "SolvedBuildDto.stance": ["StanceDto", "optional StanceDto"],
  // Older saved builds can lack these display details; native responses include them.
  "SolvedBuildDto.weaponTypeName": ["string", "optional string"],
  "SolvedBuildDto.requirements": ["CombatStateDto", "optional CombatStateDto"],
  "SolvedBuildDto.effectiveScaling": ["ScalingDto", "optional ScalingDto"],
};

export function checkDtoContract(rustSource, tsSource) {
  const rust = rustDeclarations(rustSource);
  const { declarations, typeShape } = typescriptDeclarations(tsSource);
  const usedDifferences = new Set();
  let fieldCount = 0;
  for (const [name, contract] of rust) {
    const declaration = declarations.get(name);
    assert.ok(declaration, `Missing TypeScript contract: ${name}`);
    if (contract.variants) {
      assert.ok(ts.isTypeAliasDeclaration(declaration) && ts.isUnionTypeNode(declaration.type), `Expected enum union: ${name}`);
      const values = declaration.type.types.map(node => {
        assert.ok(ts.isLiteralTypeNode(node) && ts.isStringLiteral(node.literal), `Expected string enum: ${name}`);
        return node.literal.text;
      });
      assert.deepEqual(values.sort(), contract.variants, `Enum drift: ${name}`);
      continue;
    }
    assert.ok(ts.isInterfaceDeclaration(declaration) && !declaration.heritageClauses && !declaration.typeParameters,
      `Expected plain TypeScript interface: ${name}`);
    const fields = new Map(declaration.members.map(member => {
      assert.ok(ts.isPropertySignature(member) && ts.isIdentifier(member.name) && member.type && !member.modifiers,
        `Unsupported TypeScript field: ${name}`);
      return [member.name.text, `${member.questionToken ? "optional " : ""}${typeShape(member.type)}`];
    }));
    assert.equal(fields.size, declaration.members.length, `Duplicate TypeScript field: ${name}`);
    for (const field of new Set([...contract.fields.keys(), ...fields.keys()])) {
      const key = `${name}.${field}`;
      const shapes = [contract.fields.get(field), fields.get(field)];
      if (key in differences) {
        assert.deepEqual(shapes, differences[key], `Intentional contract restriction changed: ${key}`);
        usedDifferences.add(key);
      } else {
        assert.equal(shapes[1], shapes[0], `Contract drift: ${key}`);
      }
      fieldCount++;
    }
  }
  for (const name of declarations.keys()) {
    if (name.endsWith("Dto")) assert.ok(rust.has(name), `TypeScript DTO has no Rust declaration: ${name}`);
  }
  assert.deepEqual([...usedDifferences].sort(), Object.keys(differences).sort(), "Stale contract restrictions");
  return { declarations: rust.size, fields: fieldCount };
}

// api.ts sends these only to the browser preview's mock backend.
const browserOnlyCommands = ["solve_build", "ar_bleed_frontier", "build_upgrade_series"];
// scripts/native-responsiveness.mjs times this one as its light command; the UI does not call it.
const probeOnlyCommands = ["get_data_manifest"];

// Every #[tauri::command] must be registered in lib.rs, listed in build.rs, allowed by the
// capability and called from api.ts with exactly its non-State argument names.
export function checkCommandContract({ commandSources, libSource, buildSource, capability, apiSource }) {
  const commands = new Map();
  for (const source of commandSources) {
    for (const [, name, params] of source.matchAll(/#\[tauri::command(?:\(async\))?\]\s*pub fn (\w+)\(([^)]*)\)/g)) {
      const keys = [...params.matchAll(/(\w+)\s*:\s*(State<[^>]*>|[^,]+)/g)]
        .filter(([, , type]) => !type.startsWith("State<"))
        .map(([, key]) => camelCase(key));
      assert.ok(!commands.has(name), `Duplicate command: ${name}`);
      commands.set(name, keys.sort());
    }
  }
  const names = [...commands.keys()].sort();
  const handler = /generate_handler!\[([^\]]*)\]/.exec(libSource);
  assert.ok(handler, "lib.rs must register commands with generate_handler!");
  assert.deepEqual([...handler[1].matchAll(/commands::\w+::(\w+)/g)].map(([, name]) => name).sort(), names,
    "generate_handler! must register every command exactly once");
  const listed = /const COMMANDS: &\[&str\] = &\[([^\]]*)\]/.exec(buildSource);
  assert.ok(listed, "build.rs must list the app commands");
  assert.deepEqual([...listed[1].matchAll(/"(\w+)"/g)].map(([, name]) => name).sort(), names,
    "build.rs must list every command exactly once");
  assert.deepEqual([...capability.permissions].sort(), names.map(name => `allow-${name.replace(/_/g, "-")}`).sort(),
    "the default capability must allow exactly the app commands");

  const file = ts.createSourceFile("api.ts", apiSource, ts.ScriptTarget.Latest, true);
  const called = new Set();
  const visit = node => {
    if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === "call") {
      const [command, args] = node.arguments;
      assert.ok(command && ts.isStringLiteral(command), "api.ts call() needs a literal command name");
      const keys = !args ? [] : ts.isObjectLiteralExpression(args)
        ? args.properties.map(property => property.name.getText(file)).sort()
        : assert.fail(`api.ts must pass ${command.text} arguments as an object literal`);
      called.add(command.text);
      if (browserOnlyCommands.includes(command.text)) return;
      assert.ok(commands.has(command.text), `api.ts calls unregistered command: ${command.text}`);
      assert.deepEqual(keys, commands.get(command.text), `Command argument drift: ${command.text}`);
    }
    ts.forEachChild(node, visit);
  };
  visit(file);
  for (const name of [...names, ...browserOnlyCommands]) {
    assert.ok(called.has(name) !== probeOnlyCommands.includes(name), `api.ts call drift for ${name}`);
  }
  return { commands: names.length };
}

// Rust request fields such as objective are plain Strings, so their accepted values live in
// the core parsers; the frontend's literal lists must name exactly the same ids.
const stringDomains = { ObjectiveId: "OptimizeObjective", ResultGroupingId: "ResultGrouping",
  FilterDimensionId: "FilterDimension", FilterMode: "FilterMode" };

export function checkDomainContract({ coreTypesSource, errorsSource, tsSource }) {
  const file = ts.createSourceFile("types.ts", tsSource, ts.ScriptTarget.Latest, true);
  const lists = new Map();
  const aliases = new Map();
  for (const node of file.statements) {
    if (ts.isVariableStatement(node)) {
      for (const { name, initializer } of node.declarationList.declarations) {
        const array = initializer && ts.isAsExpression(initializer) ? initializer.expression : null;
        if (array && ts.isArrayLiteralExpression(array)) lists.set(name.getText(file), array.elements.map(element => ts.isLiteralExpression(element) ? element.text : undefined));
      }
    }
    if (ts.isTypeAliasDeclaration(node)) aliases.set(node.name.text, node.type);
  }
  const literals = type => {
    if (ts.isUnionTypeNode(type)) return type.types.map(member => ts.isLiteralTypeNode(member) && ts.isLiteralExpression(member.literal) ? member.literal.text : undefined);
    const query = ts.isIndexedAccessTypeNode(type) && (ts.isParenthesizedTypeNode(type.objectType) ? type.objectType.type : type.objectType);
    return query && ts.isTypeQueryNode(query) ? lists.get(query.exprName.getText(file)) : undefined;
  };
  for (const [tsType, rustType] of Object.entries(stringDomains)) {
    const parser = new RegExp(`\\nimpl ${rustType} \\{([\\s\\S]*?)\\n\\}`).exec(coreTypesSource)?.[1];
    assert.ok(parser, `Missing core parser: ${rustType}`);
    const rustIds = [...parser.matchAll(/"(\w+)"\s*=>|=>\s*"(\w+)"/g)].map(([, parsed, written]) => parsed ?? written).sort();
    const type = aliases.get(tsType);
    assert.ok(type, `Missing TypeScript domain: ${tsType}`);
    assert.deepEqual([...(literals(type) ?? [])].sort(), rustIds, `Value domain drift: ${tsType} vs ${rustType}`);
  }
  // errorMessage() in format.ts reads a rejected command's `message` field.
  assert.match(errorsSource, /#\[derive\(Debug, Serialize\)\]\s*pub struct AppError \{\s*pub message: String,\s*\}/,
    "AppError must serialize as { message: string }");
  return { domains: Object.keys(stringDomains).length };
}

// Saved builds, shared text, backups and Compare pins hold SolvedBuildDto and every DTO it
// contains. stored-build.ts reads them through `{ ... } satisfies Fields<XDto>` tables, which
// must name exactly the native fields, so a new field cannot be dropped from saved builds.
export function checkStoredBuildContract(rustSource, storedBuildSource) {
  const rust = rustDeclarations(rustSource);
  const file = ts.createSourceFile("stored-build.ts", storedBuildSource, ts.ScriptTarget.Latest, true);
  const tables = new Map();
  const visit = node => {
    if (ts.isSatisfiesExpression(node) && ts.isTypeReferenceNode(node.type) && node.type.typeName.getText(file) === "Fields") {
      const [argument] = node.type.typeArguments ?? [];
      assert.ok(argument && ts.isTypeReferenceNode(argument) && ts.isObjectLiteralExpression(node.expression),
        `Fields tables must be object literals for one named DTO: ${node.getText(file).slice(0, 80)}`);
      const name = argument.typeName.getText(file);
      const keys = node.expression.properties.map(property => {
        assert.ok(ts.isPropertyAssignment(property) && ts.isIdentifier(property.name), `Unsupported Fields<${name}> entry`);
        return property.name.text;
      });
      tables.set(name, [...(tables.get(name) ?? []), keys.sort()]);
    }
    ts.forEachChild(node, visit);
  };
  visit(file);
  const held = new Set();
  const hold = name => {
    if (held.has(name)) return;
    assert.ok(rust.get(name)?.fields, `Missing Rust DTO: ${name}`);
    held.add(name);
    for (const shape of rust.get(name).fields.values()) for (const [nested] of shape.matchAll(/\w+Dto/g)) hold(nested);
  };
  hold("SolvedBuildDto");
  assert.deepEqual([...tables.keys()].sort(), [...held].sort(), "Stored-build field tables must cover exactly the DTOs a saved build holds");
  for (const name of held) {
    for (const keys of tables.get(name)) assert.deepEqual(keys, [...rust.get(name).fields.keys()].sort(), `Stored-build field drift: ${name}`);
  }
  return { dtos: held.size };
}

/** Field names of one dto.rs struct as they cross IPC. */
export function dtoFieldNames(rustSource, name) {
  const declaration = rustDeclarations(rustSource).get(name);
  assert.ok(declaration?.fields, `Missing Rust DTO: ${name}`);
  return [...declaration.fields.keys()].sort();
}
