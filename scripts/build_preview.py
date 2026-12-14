import pathlib
web = pathlib.Path(__file__).resolve().parent.parent / "web"
out = (web / "preview.src.html").read_text().replace(
    "/*__APP_CSS__*/", (web / "src" / "app.css").read_text())
dest = web / "preview.html"
dest.write_text(out)
print(f"{dest} {len(out):,} bytes")
