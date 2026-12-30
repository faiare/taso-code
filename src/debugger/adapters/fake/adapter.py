"""テスト用のデバッグアダプタ。ソースの行を、上から 1 行ずつ「実行」する。

`print 文` の行は出力になり、`x = 値` の行で変数が変わる。`crash` の行で、アダプタごと落ちる。
`wait` の行では、一時停止を頼まれるまで待つ。スレッドの始まりは知らせない。
"""
import json
import sys

seq = 0
source = sys.argv[1]
lines = open(source, encoding="utf-8").read().splitlines()
breakpoints = {}
stops_at_entry = False
variables = {}
line = 0
# 一時停止で抜けた `wait` の行と、まだ応じていない一時停止の頼み。
woken = 0
is_pausing = False


def send(message):
    global seq
    seq += 1
    body = json.dumps({"seq": seq, **message}).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def event(name, body=None):
    send({"type": "event", "event": name, "body": body or {}})


def advance(is_step):
    """次に止まる行まで進める。"""
    global line
    while line < len(lines):
        if line > 0:
            if lines[line - 1] == "wait" and woken != line:
                if is_pausing:
                    pause()
                return
            run(lines[line - 1])
        line += 1
        if is_step or line in breakpoints:
            reason = "step" if is_step else "breakpoint"
            event("stopped", {"reason": reason, "threadId": 1, "allThreadsStopped": True})
            return
    if lines:
        run(lines[-1])
    event("terminated")


def pause():
    """`wait` の行で止まる。"""
    global woken, is_pausing
    woken = line
    is_pausing = False
    event("stopped", {"reason": "pause", "threadId": 1, "allThreadsStopped": True})


def run(text):
    if text.startswith("print "):
        event("output", {"category": "stdout", "output": text[6:] + "\n"})
    elif text == "crash":
        sys.stderr.write("adapter crashed\n")
        sys.stderr.flush()
        sys.exit(1)
    elif " = " in text:
        name, value = text.split(" = ", 1)
        variables[name] = value


def variable(name, value, reference=0):
    return {"name": name, "value": value, "type": "text", "variablesReference": reference}


def answer(command, arguments):
    if command == "initialize":
        return {"supportsConfigurationDoneRequest": True}
    if command == "setBreakpoints":
        wanted = [item["line"] for item in arguments["breakpoints"]]
        breakpoints.clear()
        breakpoints.update({item: True for item in wanted if lines[item - 1 : item] != [""]})
        return {"breakpoints": [{"verified": item in breakpoints} for item in wanted]}
    if command == "threads":
        return {"threads": [{"id": 1, "name": "main"}]}
    if command == "stackTrace":
        place = {"name": "main.rs", "path": source}
        return {
            "stackFrames": [
                {"id": 1, "name": "inner", "source": place, "line": line, "column": 1},
                {"id": 2, "name": "outer", "source": place, "line": 1, "column": 1},
                {"id": 3, "name": "start", "line": 0, "column": 0},
            ]
        }
    if command == "scopes":
        return {"scopes": [{"name": "Locals", "variablesReference": 1, "expensive": False}]}
    if command == "variables":
        if arguments["variablesReference"] == 2:
            return {"variables": [variable("count", str(len(variables)))]}
        items = [variable(name, value) for name, value in variables.items()]
        return {"variables": [variable("all", "{…}", 2), *items]}
    if command == "evaluate":
        name = arguments["expression"]
        if name not in variables:
            raise KeyError(f"unknown name: {name}")
        return {"result": variables[name], "variablesReference": 0}
    return {}


while True:
    length = 0
    while header := sys.stdin.buffer.readline().strip():
        length = int(header.split(b":")[1])
    if not length:
        break
    request = json.loads(sys.stdin.buffer.read(length))
    command, arguments = request["command"], request.get("arguments") or {}
    reply = {"type": "response", "request_seq": request["seq"], "command": command}
    try:
        send({**reply, "success": True, "body": answer(command, arguments)})
    except KeyError as error:
        send({**reply, "success": False, "message": error.args[0]})
    if command == "launch":
        stops_at_entry = arguments.get("stopAtEntry", False)
        event("initialized")
    elif command == "configurationDone" and stops_at_entry:
        event("thread", {"reason": "started", "threadId": 1})
        event("stopped", {"reason": "entry", "threadId": 1})
        event("output", {"output": "entered\n"})
    elif command in ("configurationDone", "continue"):
        advance(False)
    elif command in ("next", "stepIn", "stepOut"):
        advance(True)
    elif command == "pause":
        # 動き出す前に届くこともある。
        if 0 < line <= len(lines) and lines[line - 1] == "wait":
            pause()
        else:
            is_pausing = True
    elif command == "disconnect":
        break
