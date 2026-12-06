"""A fake production state for an OpenTofu stack, for offline plans (#735).

The IaC oracle of ADR 0021 plans a change against what runs in production
and rejects any plan that destroys or replaces a resource. The eval has no
AWS account, so `iac_repos.py` builds production as a state file instead:
the stack's plan from an empty state, every value it leaves unknown filled
in (from the resources it references, or a placeholder), then converged
until the same configuration plans `No changes`.

Nothing here touches a cloud: plans run with fake credentials, `-refresh=false`
and no backend.
"""

from __future__ import annotations

import base64
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path
from typing import Any

# The cache `ci/check.sh` uses too: the gate passes no TF_* variable.
PLUGIN_CACHE = Path(
    os.environ.get("TF_PLUGIN_CACHE_DIR", Path.home() / ".cache" / "tofu-plugins")
)
LINEAGE = "offline-shop-prod"

# Values a provider reads at plan time. A certificate issued on the build date
# of the eval set (2026-12-05) for one year: its plan stays `No changes`
# until the renewal window opens, 30 days before it ends (2027-11-05).
FIXED = {
    "validity_start_time": "2026-12-05T00:00:00Z",
    "validity_end_time": "2027-12-05T00:00:00Z",
    "ready_for_renewal": False,
}

OFFLINE_ENV = {
    "AWS_ACCESS_KEY_ID": "offline-plan",
    "AWS_SECRET_ACCESS_KEY": "offline-plan",
    "AWS_EC2_METADATA_DISABLED": "true",
    "TF_IN_AUTOMATION": "1",
    "CHECKPOINT_DISABLE": "1",
    "TF_PLUGIN_CACHE_DIR": str(PLUGIN_CACHE),
}


def ecdsa_key(addr: str) -> dict[str, str]:
    """A fixed P-256 key for `tls_private_key.<addr>`, the same every build.

    The scalar is a hash of the address, so the state, and the eval set's
    commit hashes, do not change from one build to the next. OpenSSL fills
    in the public half. A key of the fake production, used for nothing.
    """
    d = hashlib.sha256(f"aegis-eval {LINEAGE} {addr}".encode()).digest()
    der = (
        bytes.fromhex("30310201010420") + d + bytes.fromhex("a00a06082a8648ce3d030107")
    )
    pem = (
        "-----BEGIN EC PRIVATE KEY-----\n"
        + base64.encodebytes(der).decode()
        + "-----END EC PRIVATE KEY-----\n"
    )

    def openssl(*args: str) -> str:
        return subprocess.run(
            ["openssl", "ec", *args],
            input=pem,
            capture_output=True,
            text=True,
            check=True,
        ).stdout

    return {
        "private_key_pem": openssl(),
        "public_key_pem": openssl("-pubout"),
    }


def tofu(stack: Path, data_dir: Path, *args: str) -> str:
    env = {**os.environ, **OFFLINE_ENV, "TF_DATA_DIR": str(data_dir)}
    out = subprocess.run(
        ["tofu", *args, *(["-no-color"] if args[0] in ("init", "plan") else [])],
        cwd=stack,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if out.returncode not in (0, 2):
        raise RuntimeError(f"tofu {' '.join(args)}:\n{out.stdout}\n{out.stderr}")
    return out.stdout


def init(stack: Path, data_dir: Path, *extra: str) -> None:
    PLUGIN_CACHE.mkdir(parents=True, exist_ok=True)
    tofu(stack, data_dir, "init", "-input=false", "-backend=false", *extra)


def plan_json(stack: Path, data_dir: Path, state: Path) -> dict[str, Any]:
    out = data_dir / "plan"
    tofu(
        stack,
        data_dir,
        "plan",
        "-input=false",
        "-refresh=false",
        "-lock=false",
        f"-state={state}",
        f"-out={out}",
    )
    return json.loads(tofu(stack, data_dir, "show", "-json", str(out)))


class Filler:
    """Fills the unknown values of a plan from an empty state."""

    def __init__(self, plan: dict[str, Any], schemas: dict[str, Any]) -> None:
        self.plan = plan
        self.types: dict[str, dict[str, Any]] = {}
        self.providers: dict[str, str] = {}
        for provider, schema in schemas["provider_schemas"].items():
            for rtype, rschema in schema["resource_schemas"].items():
                self.types[rtype] = rschema
                self.providers[rtype] = provider
        self.config = {
            r["address"]: r.get("expressions", {})
            for r in plan["configuration"]["root_module"].get("resources", [])
        }
        self.values: dict[str, dict[str, Any]] = {}

    def resolve(self, ref: str) -> Any:
        parts = ref.split(".")
        if len(parts) != 3:
            return None
        res = self.values.get(f"{parts[0]}.{parts[1]}")
        return None if res is None else res.get(parts[2])

    def placeholder(self, addr: str, path: list[str], typ: Any) -> Any:
        if path[-1] in FIXED:
            return FIXED[path[-1]]
        if typ == "string":
            if path[-1] == "id":
                return addr.replace(".", "-")
            if path[-1] == "arn":
                return f"arn:aws:offline:::{addr}"
            return f"{addr}.{'.'.join(path)}"
        if typ == "number":
            return 0
        if typ == "bool":
            return False
        if isinstance(typ, list) and typ[0] in ("list", "set"):
            return []
        if isinstance(typ, list) and typ[0] in ("map", "object"):
            return {}
        return None

    def fill(
        self,
        addr: str,
        after: Any,
        unknown: Any,
        expr: Any,
        block: dict,
        path: list[str],
    ) -> Any:
        attrs = block.get("attributes", {})
        nested = block.get("block_types", {})
        if unknown is True:
            name = path[-1]
            typ = attrs.get(name, {}).get("type", "string")
            refs = expr.get("references", []) if isinstance(expr, dict) else []
            if isinstance(typ, list) and typ[0] in ("list", "set") and refs:
                return [v for r in refs if (v := self.resolve(r)) is not None]
            for ref in refs:
                if (v := self.resolve(ref)) is not None:
                    return v
            return self.placeholder(addr, path, typ)
        if not isinstance(unknown, dict):
            return after
        res = dict(after or {})
        for key, sub_unknown in unknown.items():
            sub_expr = expr.get(key) if isinstance(expr, dict) else None
            if key in nested:
                items = res.get(key) or []
                exprs = sub_expr if isinstance(sub_expr, list) else []
                if isinstance(sub_unknown, list):
                    res[key] = [
                        self.fill(
                            addr,
                            items[i] if i < len(items) else {},
                            u,
                            exprs[i] if i < len(exprs) else None,
                            nested[key]["block"],
                            path + [key],
                        )
                        for i, u in enumerate(sub_unknown)
                    ]
                continue
            if isinstance(sub_unknown, list):
                current = res.get(key)
                refs = (
                    sub_expr.get("references", []) if isinstance(sub_expr, dict) else []
                )
                if current is None and refs and any(u is True for u in sub_unknown):
                    res[key] = [
                        v
                        for r in refs
                        if r.count(".") == 2 and (v := self.resolve(r)) is not None
                    ]
                else:
                    res[key] = current if current is not None else []
                continue
            res[key] = self.fill(
                addr, res.get(key), sub_unknown, sub_expr, block, path + [key]
            )
        return res

    def depends(self, addr: str) -> set[str]:
        text = json.dumps(self.config.get(addr, {}))
        return {
            ".".join(tok.split(".")[:2])
            for tok in text.split('"')
            if tok.count(".") >= 1 and tok.split(".")[0] in self.types
        } - {addr}

    def zero_values(self, addr: str, block: dict[str, Any]) -> None:
        """Zero values for unset primitives, as an SDKv2 provider stores them.

        The tls provider before 4.0 is on SDKv2, which writes `false`, `0` or
        `""` for an optional attribute the configuration leaves out; 4.0's
        state upgrade replaces a certificate whose flags are null.
        """
        zero = {"bool": False, "number": 0, "string": ""}
        values = self.values[addr]
        for name, spec in block.get("attributes", {}).items():
            if (
                values.get(name) is None
                and isinstance(spec.get("type"), str)
                and spec["type"] in zero
            ):
                values[name] = zero[spec["type"]]

    def state(self) -> dict[str, Any]:
        changes = {rc["address"]: rc for rc in self.plan["resource_changes"]}
        pending = list(changes)
        while pending:
            ready = [a for a in pending if not (self.depends(a) & set(pending))]
            if not ready:
                raise RuntimeError(f"cycle in {pending}")
            for addr in ready:
                rc = changes[addr]
                expr = self.config.get(addr, {})
                block = self.types[rc["type"]]["block"]
                self.values[addr] = self.fill(
                    addr,
                    rc["change"]["after"],
                    rc["change"]["after_unknown"],
                    expr,
                    block,
                    [],
                )
                if rc["type"].startswith("tls_"):
                    self.zero_values(addr, block)
                if rc["type"] == "tls_private_key":
                    self.values[addr].update(ecdsa_key(addr))
                pending.remove(addr)
        return {
            "version": 4,
            "terraform_version": "1.13.11",
            "serial": 1,
            "lineage": LINEAGE,
            "outputs": {},
            "check_results": None,
            "resources": [self.resource(changes[a]) for a in changes],
        }

    def resource(self, rc: dict[str, Any]) -> dict[str, Any]:
        schema = self.types[rc["type"]]
        attrs = schema["block"].get("attributes", {})
        sensitive = [
            [{"type": "get_attr", "value": name}]
            for name, spec in sorted(attrs.items())
            if spec.get("sensitive")
        ]
        return {
            "mode": "managed",
            "type": rc["type"],
            "name": rc["name"],
            "provider": f'provider["{self.providers[rc["type"]]}"]',
            "instances": [
                {
                    "schema_version": schema["version"],
                    "attributes": self.values[rc["address"]],
                    "sensitive_attributes": sensitive,
                }
            ],
        }


def converge(state: dict[str, Any], plan: dict[str, Any]) -> bool:
    """Copies the known values a plan would change into the state.

    The state is meant to be what this very configuration deployed, so any
    difference is a value the filler guessed wrong: a provider normalizing
    it (a hash of a key, a sorted list), or a default it computes.
    """
    changed = False
    by_addr = {
        f"{r['type']}.{r['name']}": r["instances"][0]["attributes"]
        for r in state["resources"]
    }
    for rc in plan.get("resource_changes", []):
        if rc["change"]["actions"] not in (
            ["update"],
            ["delete", "create"],
            ["create", "delete"],
        ):
            continue
        attrs = by_addr[rc["address"]]
        unknown = rc["change"].get("after_unknown") or {}
        for key, value in (rc["change"]["after"] or {}).items():
            # A null `after` is an attribute the configuration leaves out.
            if unknown.get(key) is True or value is None or attrs.get(key) == value:
                continue
            attrs[key] = value
            changed = True
    if changed:
        state["serial"] += 1
    return changed


def actions(plan: dict[str, Any]) -> list[str]:
    return [
        f"{rc['address']}: {'/'.join(rc['change']['actions'])}"
        for rc in plan.get("resource_changes", [])
        if rc["change"]["actions"] != ["no-op"]
    ]


def production_state(stack: Path) -> str:
    """The state of `stack` as deployed: its own config plans no change."""
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        data_dir = work / "data"
        init(stack, data_dir, "-lockfile=readonly")
        empty = work / "empty.tfstate"
        first = plan_json(stack, data_dir, empty)
        schemas = json.loads(tofu(stack, data_dir, "providers", "schema", "-json"))
        state = Filler(first, schemas).state()
        path = work / "prod.tfstate"
        for _ in range(4):
            path.write_text(json.dumps(state, indent=1))
            plan = plan_json(stack, data_dir, path)
            pending = actions(plan)
            if not pending:
                return json.dumps(state, indent=1, sort_keys=True) + "\n"
            if not converge(state, plan):
                break
        raise RuntimeError(f"{stack}: production state does not converge: {pending}")
