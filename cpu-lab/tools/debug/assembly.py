"""Resolve bindings in the checked hardware hierarchy."""

from build import require


def resolve(package, probe, report):
    """Trust the elaborated parent, never a probe's claim of manual wiring."""
    path = report["hierarchy"]
    require(path, "missing declaring instance")
    parent = path[-2] if len(path) > 1 else None
    services = parent.get("assembly", []) if parent else []
    if not services:
        require("reason" in probe, "missing native parent or explicit connection reason")
        return None

    require("reason" not in probe, "manual reason on native placement")
    child = path[-1]
    install = probe["install"]
    require(parent["id"] + "." + install == child["id"], "wrong native placement")
    # The lab stores packages under packages/<name>/ or a top-level
    # namespace. The version comes from the separately pinned manifest.
    declaration = child["canonical_path"]
    require(declaration, "missing native declaration")
    namespace = declaration.removeprefix("packages.").split(".")[0]
    name, _, version = package.partition("@")
    require(name == namespace and version and "@" not in version, "wrong native package")
    edges = [edge for edge in services if edge["dst"].startswith(install + ".")]
    require(edges and all(edge["request"] and edge["offer"] for edge in edges),
            "missing native offer or request")
    return dict(placement=child["source"], services=edges)
