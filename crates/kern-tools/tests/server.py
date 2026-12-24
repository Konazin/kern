"""A small MCP server for the tests. The argument says which kind it is."""

import json
import os
import sys

kind = sys.argv[1]
greeted = False


def send(message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


def tools(page):
    count = 60 if kind == "big" else 1
    listed = [
        {
            "name": f"sum{n}" if n else "sum",
            "description": "Adds numbers. And more.",
            "inputSchema": {"type": "object", "properties": {"numbers": {"type": "array"}}, "required": ["numbers"]},
            "annotations": {"readOnlyHint": True},
        }
        for n in range(count)
    ]
    if page is None:
        return {"tools": listed, "nextCursor": "2"}
    return {"tools": [{"name": "fail", "description": "Fails", "inputSchema": {}}, {"broken": True}]}


print("not a message", flush=True)
for line in sys.stdin:
    message = json.loads(line)
    method, params, number = message["method"], message.get("params", {}), message.get("id")
    meta = params.get("_meta", {})
    if number is None:
        greeted |= method == "notifications/initialized"
        continue
    result = {}
    if kind in ("modern", "big"):
        assert meta["io.modelcontextprotocol/protocolVersion"] == "2026-07-28"
        result["resultType"] = "complete"
        if method == "server/discover":
            send({"id": number, "result": {**result, "supportedVersions": ["2026-07-28"]}})
            continue
    elif method == "server/discover":
        if kind == "leaves":
            sys.exit("I do not know this")
        if kind != "silent":
            send({"id": number, "error": {"code": -32601, "message": "no such method"}})
        continue
    if method == "initialize":
        send({"id": number, "result": {"protocolVersion": "2025-06-18", "capabilities": {}}})
        continue
    if kind not in ("modern", "big"):
        assert greeted and not meta
        # Old servers may ask too, before they answer.
        send({"id": "s1", "method": "ping"})
        assert json.loads(sys.stdin.readline())["id"] == "s1"
    if method == "tools/list":
        send({"id": number, "result": {**result, **tools(params.get("cursor"))}})
    elif params["name"] == "fail":
        send({"id": number, "result": {**result, "isError": True, "content": [{"type": "text", "text": "it broke"}]}})
    else:
        total = f"{sum(params['arguments']['numbers'])} {os.environ.get('GIVEN')} {os.environ.get('KERN_SECRET')}"
        content = [{"type": "text", "text": total}, {"type": "image", "data": ""}]
        send({"id": number, "result": {**result, "content": content}})
