import json
import queue
import subprocess
import threading

TOOLS = {
    "search_sessions": (
        {"query"},
        {"query", "project", "source", "limit", "invocation_nonce", "since", "until", "thread_role", "exclude", "or_queries", "match"},
    ),
    "search_messages": (
        {"query"},
        {
            "query", "project", "source", "limit", "invocation_nonce", "session_id", "session_ids",
            "role", "thread_role", "since", "until", "exclude", "or_queries", "match",
            "per_session_limit", "around",
        },
    ),
    "list_recent_sessions": (
        set(),
        {"project", "source", "limit", "invocation_nonce", "since", "until", "thread_role"},
    ),
    "get_session": ({"session_id"}, {"session_id", "event_ref", "evidence_part", "max_bytes", "max_messages", "tail", "include_events", "from_seq", "to_seq", "around_seq", "before", "after", "max_chars", "cursor"}),
    "file_history": (
        {"path"},
        {
            "path", "project", "source", "kind", "limit", "target_project",
            "include_command_candidates", "cursor", "since", "until", "group_by",
        },
    ),
    "aggregate_messages": (
        set(),
        {
            "query", "or_queries", "match", "project", "source", "role", "thread_role",
            "since", "until", "exclude", "session_id", "session_ids", "group_by", "limit",
            "invocation_nonce",
        },
    ),
    "search_tool_calls": (
        set(),
        {
            "status", "tool", "kind", "query", "match", "project", "source", "since",
            "until", "session_id", "session_ids", "thread_role", "group_by", "around",
            "limit", "invocation_nonce",
        },
    ),
}


def check_mcp(binary, env, cwd, session_id, future=False):
    process = subprocess.Popen(
        [str(binary), "mcp"],
        env=env,
        cwd=cwd,
        text=True,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    lines = queue.Queue()
    threading.Thread(target=lambda: [lines.put(line) for line in process.stdout], daemon=True).start()

    def send(method, params, request_id=None):
        request = {"jsonrpc": "2.0", "method": method, "params": params}
        if request_id is not None:
            request["id"] = request_id
        process.stdin.write(json.dumps(request) + "\n")
        process.stdin.flush()
        if request_id is not None:
            while True:
                response = json.loads(lines.get(timeout=30))
                if response.get("id") == request_id:
                    assert "error" not in response, response
                    return response["result"]

    try:
        initialized = send(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "recall-contract", "version": "1"},
            },
            1,
        )
        assert initialized["capabilities"]["tools"] is not None
        send("notifications/initialized", {})
        tools = send("tools/list", {}, 2)["tools"]
        assert TOOLS.keys() <= {tool["name"] for tool in tools}, tools
        for tool in tools:
            if tool["name"] not in TOOLS:
                continue
            required, fields = TOOLS[tool["name"]]
            schema = tool["inputSchema"]
            assert set(schema.get("required", [])) == required, tool
            assert fields <= schema["properties"].keys(), tool
            assert schema.get("additionalProperties") is False, tool
            for flat_field in ("session_ids", "exclude", "or_queries"):
                if flat_field in schema["properties"]:
                    prop = schema["properties"][flat_field]
                    prop_type = prop.get("type")
                    assert prop_type == "string" or (isinstance(prop_type, list) and "string" in prop_type), (tool["name"], flat_field, prop)
            assert tool["annotations"]["readOnlyHint"] is True, tool
        result = send("tools/call", {"name": "get_session", "arguments": {"session_id": session_id}}, 3)
        if future:
            assert result.get("isError") is True and "newer than supported" in json.dumps(result), result
            return
        assert not result.get("isError", False), result
        assert "rx-agent" in json.dumps(result), result
        result = send("tools/call", {"name": "search_sessions", "arguments": {"query": "adapter", "source": "rx-agent"}}, 4)
        assert not result.get("isError", False), result
        assert session_id in json.dumps(result), result
        for request_id, path in enumerate(("src/lib.rs", "a" + "\x01" * 2000 + "z"), 5):
            result = send(
                "tools/call",
                {"name": "file_history", "arguments": {"path": path, "target_project": "github.com/recall/contract"}},
                request_id,
            )
            if path == "src/lib.rs":
                assert not result.get("isError", False), result
                sources = result["structuredContent"]["coverage"]["sources"]
                assert sources["columns"][0] == "source", result
                assert sources["rows"][0][0] == "rx-agent", result
            payload = result["structuredContent"]
            encoded = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
            assert len(encoded) <= 8800, ("default file_history bytes", len(encoded))
        agg = send(
            "tools/call",
            {"name": "aggregate_messages", "arguments": {"query": "adapter", "group_by": "source"}},
            90,
        )
        assert not agg.get("isError", False), agg
        agg_sc = agg["structuredContent"]
        assert agg_sc["index_scope"] == "local_only", agg_sc
        assert agg_sc["match"] == "all", agg_sc
        assert agg_sc["total_messages"] >= 1, agg_sc
        fh_grouped = send(
            "tools/call",
            {
                "name": "file_history",
                "arguments": {
                    "path": "src/lib.rs",
                    "target_project": "github.com/recall/contract",
                    "group_by": "session",
                },
            },
            91,
        )
        assert not fh_grouped.get("isError", False), fh_grouped
        assert fh_grouped["structuredContent"]["index_scope"] == "local_only", fh_grouped
        assert fh_grouped["structuredContent"]["total_sessions"] == 0, fh_grouped
        assert fh_grouped["structuredContent"]["coverage"]["sources"]["rows"][0][0] == "rx-agent", fh_grouped
        regex_ok = send(
            "tools/call",
            {
                "name": "search_messages",
                "arguments": {"query": "adapt[a-z]+", "match": "regex", "source": "rx-agent"},
            },
            92,
        )
        assert not regex_ok.get("isError", False), regex_ok
        assert regex_ok["structuredContent"]["index_scope"] == "local_only", regex_ok
        assert len(regex_ok["structuredContent"]["matches"]) >= 1, regex_ok
        regex_bad = send(
            "tools/call",
            {
                "name": "search_messages",
                "arguments": {"query": "[unclosed", "match": "regex"},
            },
            93,
        )
        assert regex_bad.get("isError") is True, regex_bad
        tc_err = send(
            "tools/call",
            {
                "name": "search_tool_calls",
                "arguments": {"status": "error", "group_by": "tool"},
            },
            94,
        )
        assert not tc_err.get("isError", False), tc_err
        tc_sc = tc_err["structuredContent"]
        assert tc_sc["index_scope"] == "local_only", tc_sc
        assert tc_sc["status"] == "error", tc_sc
        assert tc_sc["group_by"] == "tool", tc_sc
        assert tc_sc["scan_complete"] is True, tc_sc
        tc_bad_match = send(
            "tools/call",
            {
                "name": "search_tool_calls",
                "arguments": {"query": "adapter", "match": "keywords"},
            },
            95,
        )
        assert tc_bad_match.get("isError") is True, tc_bad_match
        process.stdin.write(
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 99,
                    "method": "tools/call",
                    "params": {"name": "search_messages", "arguments": {"query": "adapter", "bogus_field": 1}},
                }
            )
            + "\n"
        )
        process.stdin.flush()
        while True:
            unknown_resp = json.loads(lines.get(timeout=30))
            if unknown_resp.get("id") == 99:
                assert "error" in unknown_resp or unknown_resp.get("result", {}).get("isError") is True, unknown_resp
                break
    finally:
        process.stdin.close()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        process.stdout.close()
        process.stderr.close()
