# Reads a Python file without running it and prints what would stop it from loading, as JSON.
# Arguments: the file, and its text before the first change (nothing for a new file).
import ast, builtins, json, sys, symtable, warnings

# With one of these, a name may exist without being written anywhere.
DYNAMIC = {"NameError", "exec", "global_enum", "globals", "vars", "version_info", "PY2", "PY3", "_convert_"}
KNOWN = set(dir(builtins)) | {"_", "WindowsError", "reveal_type"}


def undefined(source, tree):
    used, lazy, later = {}, set(), False
    for node in ast.walk(tree):
        if isinstance(node, ast.ImportFrom):
            if any(alias.name == "*" for alias in node.names):
                return {}
            later |= node.module == "__future__" and any(alias.name == "annotations" for alias in node.names)
        if isinstance(node, (ast.Name, ast.Attribute)) and getattr(node, "id", getattr(node, "attr", "")) in DYNAMIC:
            return {}
        for field in ("annotation", "returns"):
            if isinstance(getattr(node, field, None), ast.AST):
                lazy.update(map(id, ast.walk(getattr(node, field))))
    for node in ast.walk(tree):
        if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Load) and not (later and id(node) in lazy):
            used[node.id] = min(node.lineno, used.get(node.id, node.lineno))
    missing, defined, tables = set(), set(), [symtable.symtable(source, "file", "exec")]
    for table in tables:
        tables.extend(table.get_children())
        for symbol in table.get_symbols():
            here = symbol.is_assigned() or symbol.is_imported() or symbol.is_namespace()
            if here and (table.get_type() == "module" or symbol.is_declared_global()):
                defined.add(symbol.get_name())
            elif symbol.is_referenced() and symbol.is_global() and not symbol.is_local():
                missing.add(symbol.get_name())
    # Two underscores: Python itself puts these names there, or changes them inside a class.
    return {name: used[name] for name in missing - defined - KNOWN if name in used and "__" not in name}


def check(source):
    try:
        tree = ast.parse(source)
        compile(source, "file", "exec", dont_inherit=True)
    except SyntaxError as error:
        return {"error": error.msg, "line": error.lineno, "names": {}}
    except (ValueError, RecursionError, MemoryError):
        return {"names": {}}
    return {"names": undefined(source, tree)}


warnings.simplefilter("ignore")
with open(sys.argv[1], "rb") as file:
    found = check(file.read())
found["before"] = list(check(sys.argv[2].encode())["names"]) if len(sys.argv) > 2 else []
print(json.dumps(found))
