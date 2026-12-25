"""Set the Finder view on the mounted HFS+ installer without launching Finder."""

import sys
from pathlib import Path

from ds_store import DSStore
from mac_alias import Alias


def write_layout(root: Path) -> None:
    background = root / ".background.tiff"
    alias = Alias.for_file(str(background))
    # Keep the volume ID and file ID, but never ship the builder's mount path.
    alias.volume.posix_path = "/Volumes/Mesh Talk"
    positions = {"mesh-talk.app": (166, 210), "Applications": (494, 210)}
    store = str(root / ".DS_Store")
    with DSStore.open(store, "w+") as db:
        db["."]["vSrn"] = ("long", 1)
        db["."]["icvl"] = (b"type", b"icnv")
        db["."]["bwsp"] = {
            "WindowBounds": "{{180, 150}, {660, 400}}",
            "ShowToolbar": False,
            "ContainerShowSidebar": False,
            "ShowSidebar": False,
            "ShowStatusBar": False,
            "ShowTabView": False,
            "ShowPathbar": False,
            "PreviewPaneVisibility": False,
        }
        db["."]["icvp"] = {
            "viewOptionsVersion": 1,
            "backgroundType": 2,
            "backgroundImageAlias": alias.to_bytes(),
            "gridOffsetX": 0.0,
            "gridOffsetY": 0.0,
            "gridSpacing": 100.0,
            "arrangeBy": "none",
            "showIconPreview": True,
            "showItemInfo": False,
            "labelOnBottom": True,
            "textSize": 13.0,
            "iconSize": 112.0,
            "scrollPositionX": 0.0,
            "scrollPositionY": 0.0,
        }
        for name, point in positions.items():
            db[name]["Iloc"] = point

    with DSStore.open(store, "r") as db:
        target = Alias.from_bytes(db["."]["icvp"]["backgroundImageAlias"]).target
        if target.cnid != background.stat().st_ino or target.posix_path != "/.background.tiff":
            raise ValueError("Finder background does not refer to the installer volume")
        for name, point in positions.items():
            if db[name]["Iloc"] != point:
                raise ValueError(f"Missing Finder position for {name}")


if __name__ == "__main__":
    write_layout(Path(sys.argv[1]).resolve())
