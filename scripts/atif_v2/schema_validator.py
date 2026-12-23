import datetime
import hashlib
import json
import math
from pathlib import Path
import re
from urllib.parse import urlparse


ATIF_DIR = Path(__file__).resolve().parent
PROVENANCE_FILE = ATIF_DIR / "PROVENANCE.json"
EXAMPLE_FILE = ATIF_DIR / "examples" / "session.atif.jsonl"

SCHEMA_FILES = (
    "atif-record.schema.json",
    "common-defs.schema.json",
    "canonical-actions.schema.json",
)

METADATA_KEYWORDS = frozenset({
    "$schema",
    "$id",
    "$comment",
    "$defs",
    "title",
    "description",
    "examples",
})

SUPPORTED_KEYWORDS = METADATA_KEYWORDS | frozenset({
    "$ref",
    "type",
    "const",
    "enum",
    "allOf",
    "anyOf",
    "oneOf",
    "not",
    "if",
    "then",
    "else",
    "required",
    "dependentRequired",
    "properties",
    "patternProperties",
    "additionalProperties",
    "propertyNames",
    "minProperties",
    "maxProperties",
    "items",
    "prefixItems",
    "minItems",
    "maxItems",
    "uniqueItems",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "pattern",
    "format",
})

RFC3339_RE = re.compile(
    r"^(\d{4})-(\d{2})-(\d{2})[Tt](\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(?:([Zz])|([+-])(\d{2}):(\d{2}))\Z"
)

INT64_MIN = -(1 << 63)
INT64_MAX = (1 << 63) - 1


def is_json_int(value):
    return type(value) is int


def is_json_number(value):
    if type(value) is int:
        return True
    if type(value) is float:
        return math.isfinite(value)
    return False


def json_equal(left, right):
    if type(left) is bool or type(right) is bool:
        return type(left) is type(right) and left == right
    if is_json_number(left) and is_json_number(right):
        return left == right
    if type(left) is not type(right):
        return False
    if isinstance(left, list):
        return len(left) == len(right) and all(json_equal(a, b) for a, b in zip(left, right))
    if isinstance(left, dict):
        return left.keys() == right.keys() and all(json_equal(left[k], right[k]) for k in left)
    return left == right


def parse_rfc3339_ns(text):
    if not isinstance(text, str):
        return None
    match = RFC3339_RE.match(text)
    if match is None:
        return None
    year, month, day, hour, minute, second = (int(match.group(i)) for i in range(1, 7))
    frac = match.group(7) or ""
    zulu = match.group(8)
    sign = match.group(9)
    off_hour = int(match.group(10)) if match.group(10) is not None else 0
    off_min = int(match.group(11)) if match.group(11) is not None else 0
    if hour > 23 or minute > 59 or second > 60:
        return None
    if off_hour > 23 or off_min > 59:
        return None
    leap = second == 60
    effective_second = 59 if leap else second
    try:
        base = datetime.datetime(
            year, month, day, hour, minute, effective_second, tzinfo=datetime.timezone.utc
        )
    except ValueError:
        return None
    offset_seconds = 0
    if zulu is None:
        delta = off_hour * 3600 + off_min * 60
        offset_seconds = delta if sign == "+" else -delta
    epoch = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)
    total_seconds = int((base - epoch).total_seconds()) - offset_seconds + (1 if leap else 0)
    nanos = int((frac[:9]).ljust(9, "0")) if frac else 0
    return total_seconds * 1_000_000_000 + nanos


def valid_uri(text):
    if not isinstance(text, str) or not text:
        return False
    return bool(urlparse(text).scheme)


def reject_non_finite_constant(token):
    raise ValueError(f"non-finite JSON constant: {token}")


def verify_provenance():
    errors = []
    if not PROVENANCE_FILE.is_file():
        return [f"missing provenance manifest: {PROVENANCE_FILE}"]
    manifest = json.loads(
        PROVENANCE_FILE.read_text(encoding="utf-8"), parse_constant=reject_non_finite_constant
    )
    files = manifest.get("files")
    if not isinstance(files, list) or not files:
        return ["PROVENANCE.json must declare a non-empty files list"]
    seen = set()
    for entry in files:
        rel_path = entry.get("path")
        expected = entry.get("sha256")
        if not isinstance(rel_path, str) or not isinstance(expected, str):
            errors.append(f"invalid provenance entry: {entry}")
            continue
        seen.add(rel_path)
        target = ATIF_DIR / rel_path
        if not target.is_file():
            errors.append(f"missing pinned ATIF file: {rel_path}")
            continue
        actual = hashlib.sha256(target.read_bytes()).hexdigest()
        if actual != expected:
            errors.append(f"SHA-256 mismatch for {rel_path}: expected {expected}, got {actual}")
    for required in (*SCHEMA_FILES, "examples/session.atif.jsonl", "rules.json", "LICENSE"):
        if required not in seen:
            errors.append(f"missing {required} from PROVENANCE.json")
    return errors


def check_schema_keywords(schema, doc_name, path="$"):
    errors = []
    if isinstance(schema, bool):
        return errors
    if not isinstance(schema, dict):
        return [f"{doc_name}:{path}: schema node must be object or boolean"]
    for key, value in schema.items():
        if key not in SUPPORTED_KEYWORDS:
            errors.append(f"{doc_name}:{path}: unsupported schema keyword '{key}'")
            continue
        if key in ("$defs", "properties", "patternProperties"):
            if isinstance(value, dict):
                for sub_key, sub_schema in value.items():
                    errors.extend(
                        check_schema_keywords(sub_schema, doc_name, f"{path}.{key}.{sub_key}")
                    )
        elif key in ("allOf", "anyOf", "oneOf", "prefixItems"):
            if isinstance(value, list):
                for idx, sub_schema in enumerate(value):
                    errors.extend(
                        check_schema_keywords(sub_schema, doc_name, f"{path}.{key}[{idx}]")
                    )
        elif key in ("not", "if", "then", "else", "items", "propertyNames", "additionalProperties"):
            if isinstance(value, (dict, bool)):
                errors.extend(check_schema_keywords(value, doc_name, f"{path}.{key}"))
    return errors


class SchemaRegistry:
    def __init__(self, schemas):
        self.schemas = schemas
        self.regex_cache = {}

    @classmethod
    def load(cls):
        prov_errors = verify_provenance()
        if prov_errors:
            raise RuntimeError("; ".join(prov_errors))
        schemas = {}
        keyword_errors = []
        for name in SCHEMA_FILES:
            doc = json.loads(
                (ATIF_DIR / name).read_text(encoding="utf-8"),
                parse_constant=reject_non_finite_constant,
            )
            keyword_errors.extend(check_schema_keywords(doc, name))
            schemas[name] = doc
        if keyword_errors:
            raise RuntimeError("; ".join(keyword_errors))
        return cls(schemas)

    def resolve_ref(self, current_doc, ref):
        if "#" in ref:
            file_part, fragment = ref.split("#", 1)
        else:
            file_part, fragment = ref, ""
        target_doc = file_part if file_part else current_doc
        if target_doc not in self.schemas:
            raise KeyError(f"unknown schema document in $ref '{ref}' from '{current_doc}'")
        node = self.schemas[target_doc]
        if fragment:
            if not fragment.startswith("/"):
                raise KeyError(f"unsupported $ref fragment '{ref}'")
            for raw_part in fragment[1:].split("/"):
                part = raw_part.replace("~1", "/").replace("~0", "~")
                node = node[part]
        return target_doc, node

    def compile_regex(self, pattern):
        compiled = self.regex_cache.get(pattern)
        if compiled is None:
            normalized = pattern[:-1] + r"\Z" if pattern.endswith("$") and not pattern.endswith(r"\$") else pattern
            compiled = re.compile(normalized)
            self.regex_cache[pattern] = compiled
        return compiled

    def validate(self, doc_name, schema, instance, path="$"):
        if isinstance(schema, bool):
            return [] if schema else [f"{path}: value disallowed by false schema"]
        errors = []
        for key in schema:
            if key not in SUPPORTED_KEYWORDS:
                errors.append(f"{path}: unsupported schema keyword '{key}'")
        if "$ref" in schema:
            ref_doc, ref_schema = self.resolve_ref(doc_name, schema["$ref"])
            errors.extend(self.validate(ref_doc, ref_schema, instance, path))

        if "type" in schema:
            expected_types = schema["type"]
            if isinstance(expected_types, str):
                expected_types = [expected_types]
            if not any(self._matches_type(instance, item) for item in expected_types):
                errors.append(f"{path}: expected type {schema['type']}, got {type(instance).__name__}")
                return errors

        if "const" in schema and not json_equal(instance, schema["const"]):
            errors.append(f"{path}: expected const {schema['const']!r}, got {instance!r}")

        if "enum" in schema and not any(json_equal(instance, option) for option in schema["enum"]):
            errors.append(f"{path}: value {instance!r} not in enum {schema['enum']!r}")

        if isinstance(instance, str):
            self._validate_string(schema, instance, path, errors)
        if is_json_number(instance) and type(instance) is not bool:
            self._validate_number(schema, instance, path, errors)
        if isinstance(instance, list):
            self._validate_array(doc_name, schema, instance, path, errors)
        if isinstance(instance, dict):
            self._validate_object(doc_name, schema, instance, path, errors)

        if "allOf" in schema:
            for sub_schema in schema["allOf"]:
                errors.extend(self.validate(doc_name, sub_schema, instance, path))
        if "anyOf" in schema:
            if not any(not self.validate(doc_name, sub, instance, path) for sub in schema["anyOf"]):
                errors.append(f"{path}: failed all anyOf branches")
        if "oneOf" in schema:
            matches = sum(
                1 for sub in schema["oneOf"] if not self.validate(doc_name, sub, instance, path)
            )
            if matches != 1:
                errors.append(f"{path}: expected exactly 1 oneOf match, got {matches}")
        if "not" in schema and not self.validate(doc_name, schema["not"], instance, path):
            errors.append(f"{path}: value must not match 'not' schema")
        if "if" in schema:
            if not self.validate(doc_name, schema["if"], instance, path):
                if "then" in schema:
                    errors.extend(self.validate(doc_name, schema["then"], instance, path))
            elif "else" in schema:
                errors.extend(self.validate(doc_name, schema["else"], instance, path))
        return errors

    def _validate_string(self, schema, instance, path, errors):
        if "minLength" in schema and len(instance) < schema["minLength"]:
            errors.append(f"{path}: string length {len(instance)} < minLength {schema['minLength']}")
        if "maxLength" in schema and len(instance) > schema["maxLength"]:
            errors.append(f"{path}: string length {len(instance)} > maxLength {schema['maxLength']}")
        if "pattern" in schema and self.compile_regex(schema["pattern"]).search(instance) is None:
            errors.append(f"{path}: string {instance!r} does not match pattern {schema['pattern']!r}")
        if "format" in schema:
            fmt = schema["format"]
            if fmt == "date-time":
                if parse_rfc3339_ns(instance) is None:
                    errors.append(f"{path}: invalid RFC 3339 timestamp {instance!r}")
            elif fmt == "uri":
                if not valid_uri(instance):
                    errors.append(f"{path}: invalid URI {instance!r}")
            else:
                errors.append(f"{path}: unsupported schema format '{fmt}'")

    @staticmethod
    def _validate_number(schema, instance, path, errors):
        if is_json_int(instance) and not (INT64_MIN <= instance <= INT64_MAX):
            errors.append(f"{path}: integer {instance} out of int64 wire range")
        if "minimum" in schema and instance < schema["minimum"]:
            errors.append(f"{path}: {instance} < minimum {schema['minimum']}")
        if "maximum" in schema and instance > schema["maximum"]:
            errors.append(f"{path}: {instance} > maximum {schema['maximum']}")
        if "exclusiveMinimum" in schema and instance <= schema["exclusiveMinimum"]:
            errors.append(f"{path}: {instance} <= exclusiveMinimum {schema['exclusiveMinimum']}")
        if "exclusiveMaximum" in schema and instance >= schema["exclusiveMaximum"]:
            errors.append(f"{path}: {instance} >= exclusiveMaximum {schema['exclusiveMaximum']}")

    def _validate_array(self, doc_name, schema, instance, path, errors):
        if "minItems" in schema and len(instance) < schema["minItems"]:
            errors.append(f"{path}: array length {len(instance)} < minItems {schema['minItems']}")
        if "maxItems" in schema and len(instance) > schema["maxItems"]:
            errors.append(f"{path}: array length {len(instance)} > maxItems {schema['maxItems']}")
        if schema.get("uniqueItems"):
            for i in range(len(instance)):
                for j in range(i + 1, len(instance)):
                    if json_equal(instance[i], instance[j]):
                        errors.append(f"{path}: duplicate array items at indices {i} and {j}")
                        break
        prefix_len = 0
        if "prefixItems" in schema:
            prefix_items = schema["prefixItems"]
            prefix_len = len(prefix_items)
            for idx, sub_schema in enumerate(prefix_items):
                if idx < len(instance):
                    errors.extend(self.validate(doc_name, sub_schema, instance[idx], f"{path}[{idx}]"))
        if "items" in schema:
            item_schema = schema["items"]
            for idx in range(prefix_len, len(instance)):
                errors.extend(self.validate(doc_name, item_schema, instance[idx], f"{path}[{idx}]"))

    def _validate_object(self, doc_name, schema, instance, path, errors):
        if "minProperties" in schema and len(instance) < schema["minProperties"]:
            errors.append(
                f"{path}: object has {len(instance)} properties < minProperties {schema['minProperties']}"
            )
        if "maxProperties" in schema and len(instance) > schema["maxProperties"]:
            errors.append(
                f"{path}: object has {len(instance)} properties > maxProperties {schema['maxProperties']}"
            )
        if "required" in schema:
            for req in schema["required"]:
                if req not in instance:
                    errors.append(f"{path}: missing required property '{req}'")
        if "dependentRequired" in schema:
            for prop, deps in schema["dependentRequired"].items():
                if prop in instance:
                    for dep in deps:
                        if dep not in instance:
                            errors.append(f"{path}: property '{prop}' requires '{dep}'")
        if "propertyNames" in schema:
            name_schema = schema["propertyNames"]
            for key in instance:
                errors.extend(self.validate(doc_name, name_schema, key, f"{path}.<key:{key}>"))
        props = schema.get("properties", {})
        pattern_props = schema.get("patternProperties", {})
        additional = schema.get("additionalProperties", True)
        for key, value in instance.items():
            matched = False
            if key in props:
                matched = True
                errors.extend(self.validate(doc_name, props[key], value, f"{path}.{key}"))
            for pattern, pat_schema in pattern_props.items():
                if self.compile_regex(pattern).search(key) is not None:
                    matched = True
                    errors.extend(self.validate(doc_name, pat_schema, value, f"{path}.{key}"))
            if not matched:
                if additional is False:
                    errors.append(f"{path}: unexpected property '{key}'")
                elif isinstance(additional, dict):
                    errors.extend(self.validate(doc_name, additional, value, f"{path}.{key}"))

    @staticmethod
    def _matches_type(value, expected):
        if expected == "object":
            return isinstance(value, dict)
        if expected == "array":
            return isinstance(value, list)
        if expected == "string":
            return isinstance(value, str)
        if expected == "boolean":
            return type(value) is bool
        if expected == "null":
            return value is None
        if expected == "integer":
            return type(value) is int
        if expected == "number":
            return is_json_number(value)
        return False
