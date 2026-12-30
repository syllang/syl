"""Resolve bindings in the checked hardware hierarchy."""

from build import require


def native(probe, report):
    """Resolve a named placement from the compiler's frozen parent edges."""
    path = report["hierarchy"]
    require(len(path) >= 2, "native probe has no parent")
    parent, child = path[-2:]
    install = probe["install"]
    require(parent["id"] + "." + install == child["id"], "wrong native placement")
    edges = [edge for edge in parent.get("assembly", [])
             if edge["dst"].startswith(install + ".")]
    require(edges and all(edge["request"] and edge["offer"] for edge in edges),
            "missing native offer or request")
    return dict(placement=child["source"], services=edges)
