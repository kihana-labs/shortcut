#!/usr/bin/env python3
"""Curated Utilities plugin for Shortcut using shortcut-sdk's JSON stdio protocol.

Reads a single PluginRequest JSON object from stdin and writes one PluginResponse JSON object to stdout.
"""

import base64
import binascii
import datetime
import hashlib
import json
import re
import sys
import urllib.parse
import uuid

PERCENT_ENCODED_RE = re.compile(r"%[0-9a-fA-F]{2}")


def handle_commands():
    return {
        "status": "commands",
        "commands": [
            {
                "id": "uuid",
                "title": "Generate UUID",
                "subtitle": "Create a random UUID v4 and copy to clipboard",
                "leader": "uuid",
                "keywords": ["guid", "random", "id", "uuid4"],
                "icon": "#",
                "arguments": [],
                "can_run_without_args": True,
                "mode": "action",
            },
            {
                "id": "b64",
                "title": "Base64 Encode",
                "subtitle": "Encode inline text to Base64",
                "leader": "b64",
                "keywords": ["encode", "base64", "dev", "utilities"],
                "icon": "≡",
                "arguments": [
                    {"name": "text", "placeholder": "Text to encode...", "required": True}
                ],
                "can_run_without_args": False,
                "mode": "action",
            },
            {
                "id": "b64d",
                "title": "Base64 Decode",
                "subtitle": "Decode Base64 (standard or URL-safe) to UTF-8 text",
                "leader": "b64d",
                "keywords": ["decode", "base64", "dev", "utilities"],
                "icon": "≡",
                "arguments": [
                    {"name": "base64", "placeholder": "Base64 string...", "required": True}
                ],
                "can_run_without_args": False,
                "mode": "action",
            },
            {
                "id": "url",
                "title": "URL Encode / Decode",
                "subtitle": "Percent-encode text or auto-decode %XX URL strings",
                "leader": "url",
                "keywords": ["urlencode", "urldecode", "percent", "uri", "escape"],
                "icon": "↗",
                "arguments": [
                    {"name": "text", "placeholder": "Text or URL-encoded string...", "required": True}
                ],
                "can_run_without_args": False,
                "mode": "action",
            },
            {
                "id": "sha",
                "title": "SHA-256 Hash",
                "subtitle": "Compute the SHA-256 hex digest of inline text",
                "leader": "sha",
                "keywords": ["hash", "sha256", "digest", "checksum", "crypto"],
                "icon": "#",
                "arguments": [
                    {"name": "text", "placeholder": "Text to hash...", "required": True}
                ],
                "can_run_without_args": False,
                "mode": "action",
            },
            {
                "id": "time",
                "title": "Current Time & Epoch",
                "subtitle": "Inspect and copy formatted timestamps",
                "leader": "now",
                "keywords": ["clock", "date", "unix", "timestamp", "utc", "epoch"],
                "icon": "◷",
                "arguments": [],
                "can_run_without_args": True,
                "mode": "view",
            },
        ],
    }


def decode_base64_text(raw: str):
    cleaned = "".join(raw.split())
    if not cleaned:
        return None, "Type Base64 text to decode"
    padded = cleaned + ("=" * ((4 - len(cleaned) % 4) % 4))
    try:
        # Support both standard (+/) and URL-safe (-_) alphabets.
        normalized = padded.replace("-", "+").replace("_", "/")
        decoded_bytes = base64.b64decode(normalized, validate=True)
        return decoded_bytes.decode("utf-8"), None
    except (binascii.Error, ValueError):
        return None, "Invalid Base64 input"
    except UnicodeDecodeError:
        return None, "Decoded bytes are not valid UTF-8"


def transform_url_text(text: str):
    if PERCENT_ENCODED_RE.search(text):
        return urllib.parse.unquote(text), "URL Decode"
    return urllib.parse.quote(text, safe=""), "URL Encode"


def handle_preview(command_id, args):
    text = args[0] if args else ""

    if command_id == "b64":
        if not text:
            return {
                "status": "preview",
                "preview": {
                    "title": "Base64 Encode",
                    "detail": "Type text to preview Base64 output",
                    "ready": False,
                    "hint": "Space/Tab to enter text",
                },
            }
        encoded = base64.b64encode(text.encode("utf-8")).decode("ascii")
        return {
            "status": "preview",
            "preview": {
                "title": "Base64 Encode",
                "detail": encoded,
                "ready": True,
                "hint": "Enter copy",
            },
        }

    if command_id == "b64d":
        if not text:
            return {
                "status": "preview",
                "preview": {
                    "title": "Base64 Decode",
                    "detail": "Paste or type Base64 text to decode",
                    "ready": False,
                    "hint": "Space/Tab to enter Base64",
                },
            }
        decoded, err = decode_base64_text(text)
        if err is not None:
            return {
                "status": "preview",
                "preview": {
                    "title": "Base64 Decode",
                    "detail": err,
                    "ready": False,
                    "hint": "Invalid Base64",
                },
            }
        return {
            "status": "preview",
            "preview": {
                "title": "Base64 Decode",
                "detail": decoded.replace("\n", " ↵ "),
                "ready": True,
                "hint": "Enter copy",
            },
        }

    if command_id == "url":
        if not text:
            return {
                "status": "preview",
                "preview": {
                    "title": "URL Encode / Decode",
                    "detail": "Type text to encode, or %XX text to decode",
                    "ready": False,
                    "hint": "Space/Tab to enter text",
                },
            }
        result, mode_title = transform_url_text(text)
        return {
            "status": "preview",
            "preview": {
                "title": mode_title,
                "detail": result,
                "ready": True,
                "hint": "Enter copy",
            },
        }

    if command_id == "sha":
        if not text:
            return {
                "status": "preview",
                "preview": {
                    "title": "SHA-256 Hash",
                    "detail": "Type text to compute SHA-256 hex digest",
                    "ready": False,
                    "hint": "Space/Tab to enter text",
                },
            }
        digest = hashlib.sha256(text.encode("utf-8")).hexdigest()
        return {
            "status": "preview",
            "preview": {
                "title": "SHA-256",
                "detail": digest,
                "ready": True,
                "hint": "Enter copy",
            },
        }

    return {"status": "preview", "preview": None}


def build_time_view():
    now_utc = datetime.datetime.now(datetime.timezone.utc)
    now_local = now_utc.astimezone()
    epoch_s = str(int(now_utc.timestamp()))
    epoch_ms = str(int(now_utc.timestamp() * 1000))
    iso_utc = now_utc.isoformat().replace("+00:00", "Z")
    iso_local = now_local.strftime("%Y-%m-%d %H:%M:%S %Z")
    date_local = now_local.strftime("%Y-%m-%d")

    entries = [
        ("iso_utc", iso_utc, "ISO-8601 UTC", "UTC"),
        ("local", iso_local, "Local Time", "LOCAL"),
        ("epoch_s", epoch_s, "Unix Timestamp (seconds)", "SEC"),
        ("epoch_ms", epoch_ms, "Unix Timestamp (milliseconds)", "MS"),
        ("date", date_local, "ISO Date (Local)", "DATE"),
    ]

    items = []
    for item_id, value, label, tag in entries:
        detail_view = {
            "kind": "detail",
            "title": label,
            "subtitle": tag,
            "body": value,
            "metadata": [
                {"label": "Format", "value": label},
                {"label": "UTC", "value": iso_utc},
                {"label": "Epoch (s)", "value": epoch_s},
            ],
            "actions": [
                {
                    "id": "copy",
                    "title": "Copy Value",
                    "shortcut": "Enter",
                    "style": "default",
                    "target": {
                        "kind": "direct",
                        "effects": [
                            {"kind": "copy_to_clipboard", "text": value},
                            {"kind": "show_hud", "message": f"Copied {value}"},
                            {"kind": "hide_window"},
                        ],
                    },
                }
            ],
        }
        items.append(
            {
                "id": item_id,
                "title": value,
                "subtitle": label,
                "icon": "◷",
                "accessories": [{"kind": "tag", "value": tag}],
                "keywords": [label, tag, value],
                "actions": [
                    {
                        "id": "copy",
                        "title": "Copy to Clipboard",
                        "shortcut": "Enter",
                        "style": "default",
                        "target": {
                            "kind": "direct",
                            "effects": [
                                {"kind": "copy_to_clipboard", "text": value},
                                {"kind": "show_hud", "message": f"Copied {value}"},
                                {"kind": "hide_window"},
                            ],
                        },
                    },
                    {
                        "id": "inspect",
                        "title": "Inspect Details",
                        "shortcut": "⌘I",
                        "style": "default",
                        "target": {
                            "kind": "direct",
                            "effects": [{"kind": "push_view", "view": detail_view}],
                        },
                    },
                ],
            }
        )

    return {
        "kind": "list",
        "title": "Current Time & Epoch",
        "search_placeholder": "Filter time formats...",
        "filter_mode": "core_fuzzy",
        "items": items,
    }


def handle_execute(command_id, args):
    text = args[0] if args else ""

    if command_id == "uuid":
        value = str(uuid.uuid4())
        return {
            "status": "effects",
            "effects": [
                {"kind": "copy_to_clipboard", "text": value},
                {"kind": "show_hud", "message": f"Copied {value}"},
                {"kind": "hide_window"},
            ],
        }

    if command_id == "b64":
        if not text:
            return {"status": "error", "message": "text argument is required"}
        encoded = base64.b64encode(text.encode("utf-8")).decode("ascii")
        return {
            "status": "effects",
            "effects": [
                {"kind": "copy_to_clipboard", "text": encoded},
                {"kind": "show_hud", "message": "Copied Base64"},
                {"kind": "hide_window"},
            ],
        }

    if command_id == "b64d":
        decoded, err = decode_base64_text(text)
        if err is not None:
            return {"status": "error", "message": err}
        return {
            "status": "effects",
            "effects": [
                {"kind": "copy_to_clipboard", "text": decoded},
                {"kind": "show_hud", "message": "Copied decoded text"},
                {"kind": "hide_window"},
            ],
        }

    if command_id == "url":
        if not text:
            return {"status": "error", "message": "text argument is required"}
        result, mode_title = transform_url_text(text)
        hud = "Copied decoded URL" if mode_title == "URL Decode" else "Copied encoded URL"
        return {
            "status": "effects",
            "effects": [
                {"kind": "copy_to_clipboard", "text": result},
                {"kind": "show_hud", "message": hud},
                {"kind": "hide_window"},
            ],
        }

    if command_id == "sha":
        if not text:
            return {"status": "error", "message": "text argument is required"}
        digest = hashlib.sha256(text.encode("utf-8")).hexdigest()
        return {
            "status": "effects",
            "effects": [
                {"kind": "copy_to_clipboard", "text": digest},
                {"kind": "show_hud", "message": "Copied SHA-256"},
                {"kind": "hide_window"},
            ],
        }

    if command_id == "time":
        return {
            "status": "effects",
            "effects": [{"kind": "push_view", "view": build_time_view()}],
        }

    return {"status": "error", "message": f"unknown command `{command_id}`"}


def main():
    try:
        raw = sys.stdin.read()
        req = json.loads(raw)
        method = req.get("method")

        if method == "commands":
            res = handle_commands()
        elif method == "preview":
            res = handle_preview(req.get("command_id", ""), req.get("args", []))
        elif method == "execute":
            res = handle_execute(req.get("command_id", ""), req.get("args", []))
        else:
            res = {"status": "error", "message": f"unsupported method `{method}`"}
    except Exception as exc:  # noqa: BLE001 — return clean JSON protocol error
        res = {"status": "error", "message": str(exc)}

    sys.stdout.write(json.dumps(res))


if __name__ == "__main__":
    main()
