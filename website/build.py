#!/usr/bin/env python3
"""Build the midad documentation site into site/docs/.

The site is static: this script turns the Markdown under website/content/ into
HTML, generates the reference pages from the compiler itself, and runs every
example so a stale example fails the build.

  python3 website/build.py                    # write site/ (docs and crawler files)
  python3 website/build.py --check            # build twice, fail unless the bytes match
  python3 website/build.py --midad PATH       # use a specific binary

None of the output is committed: the pages workflow builds it and deploys it.
The version the site states comes from the workspace Cargo.toml, and the build
refuses to run if the binary it is given is a different version.

Generated, never written by hand:
  reference/types.html        from `midad spec --json`
  reference/builtins.html     from `midad spec --json`
  reference/operators.html    from `midad spec --json`
  reference/layout.html       from `midad spec --json`
  reference/diagnostics.html  from `midad explain --json`
  reference/diagnostics/*.html one page per code, from `midad explain CODE`
  cli/index.html              the usage text, from `midad` with no arguments
  limits.html                 from docs/LIMITS.md, rendered unedited
  search-index.json           from the pages this build produced

Everything else under site/docs/ is written content from website/content/.

Four more files are written one level up, at the site root, for search engines,
for the AI crawlers and for language models, and --check compares them too:

  llms.txt        the curated index, in the llms.txt convention
  llms-full.txt   every page as plain Markdown, for a model that wants the lot
  robots.txt      the crawlers this site welcomes, by name
  sitemap.xml     every page, with a lastmod

The logo is copied next to them, because the favicon and the Open Graph tags
point at it.
"""

import argparse
import gzip
import html as htmlmod
import json
import posixpath
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import tempfile

import emit_app
import time
import urllib.error
import urllib.parse
import urllib.request
from html.parser import HTMLParser

ROOT = pathlib.Path(__file__).resolve().parent.parent
CONTENT = ROOT / "website" / "content"
# The web library ships in the repository as literate modules: the .md files are
# both the documentation and the source, so the site pages copy them in rather
# than restating them.
WEB_LIB = ROOT / "lib" / "midad-web"
ASSETS = ROOT / "website" / "assets"
PUBLIC = ROOT / "website" / "app" / "public"
SITE = ROOT / "site" / "docs"
SITE_ROOT = ROOT / "site"

try:
    import markdown
except ImportError:  # pragma: no cover - the message is the point
    sys.exit("build.py needs the `markdown` package: pip install -r website/requirements.txt")

SITE_NAME = "midad"
SITE_URL = "https://midad.dev"
DOCS_URL = SITE_URL + "/docs"
REPO = "https://github.com/midadlang/midad"
RELEASES = REPO + "/releases"
ISSUES = REPO + "/issues"
LOGO = SITE_URL + "/assets/og-image.png"
APP_DIR = ROOT / "website" / "app"
APP_CONTENT = APP_DIR / "src" / "content"
APP_SLICE = ["/docs/handbook/types", "/docs/handbook/mutation",
             "/docs/reference/builtins"]

WORDMARK = ((ASSETS / "midad-mark-optical.svg").read_text().replace(
    "<svg ", '<svg class="mark" ', 1).strip()
    + (ASSETS / "wordmark.svg").read_text().replace(
        "<svg ", '<svg class="wordmark" ', 1).strip())

# The one sentence the whole site repeats, because it is the sentence a model
# should be able to quote back.
ONE_LINE = ("midad is the AI-native language, the language agents write: a .md file "
            "with a midad: header is a program, the prose is its documentation, and the "
            "fenced blocks are the code.")

def app_route_of(src):
    """The app's URL path for a page: trailing slash, no .html, anywhere.

    Documentation lives under /docs/. A release is not documentation, so it
    lives under /releases/ instead, at the same depth its source sits in.
    """
    if src == LAUNCH:
        return "/launch/"
    if src.startswith("changelog/"):
        if src == "changelog/index.md":
            return "/changelog/"
        return "/changelog/" + src[len("changelog/"):-3] + "/"
    if src.startswith("blog/"):
        if src == "blog/index.md":
            return "/blog/"
        return "/blog/" + src[len("blog/"):-3] + "/"
    if src.startswith("releases/"):
        if src.endswith("index.md"):
            return "/" + src[: -len("index.md")]
        return "/" + src[:-3] + "/"
    if src == "index.md":
        return "/docs/"
    if src.endswith("index.md"):
        return "/docs/" + src[: -len("index.md")]
    return f"/docs/{src[:-3]}/"


def app_page_name(src):
    """The content file name for a page, derived from its route."""
    if src == "index.md":
        return "index"
    stem = src[: -len("index.md")] if src.endswith("index.md") else src[:-3]
    return stem.rstrip("/").replace("/", "-")


def app_links(html, src):
    """Rewrite a page's internal links to the URL the app serves.

    The static pages are files next to each other; the app serves directories.
    A link written for the file layout is one level short, so each one is
    recomputed from the page's own route. Relative links only, because the site
    is served under a base path and an absolute /docs/... would miss it.
    """
    here = pathlib.PurePosixPath(src).parent
    base = pathlib.PurePosixPath(app_route_of(src).strip("/"))

    def fix(m):
        href = m.group(1)
        if href.startswith(("http://", "https://", "#", "mailto:", "data:")):
            return m.group(0)
        path, sep, frag = href.partition("#")
        if not path:
            return m.group(0)
        page = path.rstrip("/")
        for suffix in (".html", ".md"):
            if page.endswith(suffix):
                page = page[: -len(suffix)]
                break
        else:
            if "." in page.rsplit("/", 1)[-1]:
                return m.group(0)      # a real file, not a page
        # resolve the link in the source tree, then ask where that page is served:
        # documentation goes to /docs/, a release goes to /releases/
        source = posixpath.normpath((here / page).as_posix())
        target = app_route_of(source + ".md" if source != "index" else "index.md").strip("/")
        rel = os.path.relpath(target or ".", str(base)).replace(os.sep, "/")
        if rel == ".":
            rel = "./"
        elif not rel.endswith("/"):
            rel += "/"
        return f'href="{rel}{sep}{frag}"'

    return re.sub(r'href="([^"]*)"', fix, html)


def app_blocks(blocks, src):
    """The same blocks, with the app's URLs in them."""
    for block in blocks:
        for field in ("html", "codeHtml"):
            if isinstance(block.get(field), str):
                block[field] = app_links(block[field], src)
    return blocks


def app_url(route):
    """The URL the Angular app serves: no .html, and no trailing slash on a section.

    The static pages this build also writes end in .html; a prerendered route
    does not, and a canonical pointing at a URL the site does not serve is worse
    than no canonical at all.
    """
    return SITE_URL + ("" if route == "/" else route.rstrip("/") + "/")


def app_crumbs(crumbs_html):
    """Breadcrumbs as app routes: RouterLink resolves those under the base path."""
    trail = []
    for crumb in emit_app.crumbs_of(crumbs_html):
        href = crumb["href"]
        if href.startswith(SITE_URL):
            href = href[len(SITE_URL):] or "/"
        if href.endswith(".html"):
            href = href[:-5] + "/"
        if href.startswith("/docs") and not href.endswith("/"):
            href += "/"
        trail.append({"href": href, "label": crumb["label"]})
    return trail


def app_jsonld(ld):
    """The same structured data, with the app's URLs instead of the .html ones."""
    if not ld:
        return None
    text = re.sub(r"\.html(?=[\"#])", "", ld)
    text = text.replace("/index#", "/#").replace('/index"', '/"')
    return json.loads(text)


def workspace_version():
    """The version this site documents, read from the workspace Cargo.toml.

    Read, never written here: a literal goes stale the moment the language cuts
    a release, and the site would then describe a binary that does not exist.
    """
    text = (ROOT / "Cargo.toml").read_text()
    m = re.search(r"^\[workspace\.package\][\s\S]*?^version\s*=\s*\"([^\"]+)\"", text, re.M)
    if m is None:
        m = re.search(r"^version\s*=\s*\"([^\"]+)\"", text, re.M)
    if m is None:
        sys.exit("build.py reads the documented version from Cargo.toml and found no version key")
    return m.group(1)


VERSION = workspace_version()

PLAYGROUND_WASM = APP_DIR / "public" / "playground" / "midad.wasm"


def fill_wasm_size(body):
    """The playground module's size, read from the module the site serves.

    The page used to type this number, and it drifted the first time the module
    grew. The number comes from the file the page will actually fetch, so there
    is nothing to keep in step; a build with no module fails instead of printing
    a size from nowhere.
    """
    if "{{wasm_" not in body:
        return body
    if not PLAYGROUND_WASM.exists():
        sys.exit(f"missing playground module: {PLAYGROUND_WASM}\n"
                 "  build it first: sh website/playground/build.sh")
    raw = PLAYGROUND_WASM.stat().st_size
    gzipped = len(gzip.compress(PLAYGROUND_WASM.read_bytes(), 9))
    body = body.replace("{{wasm_mb}}", f"{raw / (1024 * 1024):.1f}")
    body = body.replace("{{wasm_kb}}", str(round(gzipped / 1024)))
    if "{{wasm_" in body:
        sys.exit("a page asks for a module size this build does not fill: "
                 "only {{wasm_mb}} and {{wasm_kb}} are known")
    return body


def long_description():
    return (f"midad {VERSION} is a single binary with no runtime to install. A program is "
            "type-checked by `midad check`, runs in the interpreter with `midad run`, serves "
            "HTTP when it has `route:` blocks, and compiles ahead of time to a native "
            "executable with `midad build --native-all`, through a C backend or a Cranelift "
            "backend. Permissions are declared in the file's frontmatter. MIT licensed.")


def release_date():
    """The date of the release this site documents, for sitemap lastmod.

    Deliberately a file in the repository rather than the clock or git history:
    two builds of the same tree have to produce the same bytes, or --check
    cannot prove the build is deterministic.
    """
    text = (ROOT / "CHANGELOG.md").read_text()
    m = re.search(rf"^##\s+{re.escape(VERSION)}\s+-\s+(\d{{4}}-\d{{2}}-\d{{2}})", text, re.M)
    if m is None:
        m = re.search(r"^##\s+\d+\.\d+\.\d+\s+-\s+(\d{4}-\d{2}-\d{2})", text, re.M)
    if m is None:
        sys.exit("build.py reads the site's lastmod from CHANGELOG.md and found no dated release entry")
    return m.group(1)


SITE_DATE = release_date()
ROOT_OUTPUTS = ["llms.txt", "llms-full.txt", "robots.txt", "sitemap.xml"]


def changelog_releases():
    """Every release CHANGELOG.md records, newest first.

    The changelog is the only input: a version gets a page because someone wrote
    its entry down, not because a tag or an API said so. Adding an entry is the
    whole job, and the build does the rest.
    """
    text = (ROOT / "CHANGELOG.md").read_text()
    heads = list(re.finditer(r"^##\s+(\d+\.\d+\.\d+)\s+-\s+(\d{4}-\d{2}-\d{2})\s*$",
                             text, re.M))
    if not heads:
        sys.exit("build.py reads releases from CHANGELOG.md and found no dated entry")
    out = []
    for i, head in enumerate(heads):
        end = heads[i + 1].start() if i + 1 < len(heads) else len(text)
        body = text[head.end():end].strip("\n")
        summary = None
        for line in body.splitlines():
            found = re.match(r"^Summary:\s*(.+?)\s*$", line)
            if found:
                summary = found.group(1)
                break
        out.append({"version": head.group(1), "date": head.group(2),
                    "summary": summary, "body": body})
    return out


CHANGELOG_RELEASES = changelog_releases()


def release_slug(version):
    """A version as a URL directory: 0.2.0 is /releases/0-2-0/.

    A dot in the last segment would read as a file name to every link checker
    the site has, so the dots become dashes.
    """
    return version.replace(".", "-")


RELEASE_SOURCES = [f"releases/{release_slug(r['version'])}.md" for r in CHANGELOG_RELEASES]

# The navigation, in reading order. (section title, [(source path, label)])
NAV = [
    ("Start", [
        ("index.md", "Overview"),
        ("getting-started/install.md", "Install"),
        ("getting-started/first-program.md", "Your first program"),
        ("playground.md", "Playground"),
        ("demo.md", "Watch it run"),
        ("getting-started/project.md", "A project"),
        ("tutorial/index.md", "Build a real program"),
        ("getting-started/deployment.md", "Deploying a site"),
        ("faq.md", "FAQ"),
        ("upgrading.md", "Upgrading from 0.1.x"),
    ]),
    ("Learn", [
        ("learn/index.md", "Start here"),
        ("learn/01-run-a-program.md", "1. Run a program"),
        ("learn/02-values.md", "2. Values and types"),
        ("learn/03-decisions.md", "3. Decisions and loops"),
        ("learn/04-functions.md", "4. Functions"),
        ("learn/05-lists-and-maps.md", "5. Lists, maps and copies"),
        ("learn/06-missing-and-errors.md", "6. Missing values and errors"),
        ("learn/07-files-and-grants.md", "7. Files and grants"),
        ("learn/08-a-project-and-a-server.md", "8. A project and a server"),
        ("learn/09-state-build-ship.md", "9. State, build and ship"),
        ("tour/index.md", "The whole language in one program"),
    ]),
    ("Handbook", [
        ("handbook/types.md", "Types and values"),
        ("handbook/strings.md", "Strings"),
        ("handbook/time.md", "Time"),
        ("handbook/hashing.md", "Hashing, hex and randomness"),
        ("handbook/control-flow.md", "Control flow"),
        ("handbook/mutation.md", "Mutation and copying"),
        ("handbook/functions.md", "Functions"),
        ("handbook/modules.md", "Modules and imports"),
        ("handbook/permissions.md", "Permissions and the frontmatter"),
        ("handbook/security.md", "The security model"),
        ("handbook/routes.md", "Routes and serving"),
        ("handbook/templates.md", "HTML templates"),
        ("handbook/native.md", "Calling a native library"),
        ("handbook/intents.md", "AI intents"),
        ("handbook/database.md", "The database layer"),
        ("handbook/errors.md", "Errors and diagnostics"),
        ("cookbook.md", "Cookbook"),
        ("handbook/layout.md", "Project layout"),
        ("handbook/performance.md", "Measured performance"),
    ]),
    ("Web library", [
        ("web/index.md", "midad-web"),
        ("web/request.md", "Reading a request"),
        ("web/responses.md", "Responses"),
        ("web/validate.md", "Validation"),
        ("web/session.md", "Sessions and cookies"),
        ("web/passwords.md", "Passwords"),
        ("web/view.md", "Views and escaping"),
        ("web/uploads.md", "Uploads"),
        ("web/client.md", "Calling another service"),
        ("web/answer.md", "Reading an answer"),
        ("web/demo.md", "A demo app"),
    ]),
    ("Reference", [
        ("reference/index.md", "Reference home"),
        ("reference/types.md", "Types"),
        ("reference/builtins.md", "Builtins"),
        ("reference/operators.md", "Operators"),
        ("reference/layout.md", "Layout rules"),
        ("reference/diagnostics.md", "Diagnostic codes"),
    ]),
    ("CLI", [
        ("cli/index.md", "Command overview"),
        ("cli/check.md", "midad check"),
        ("cli/run.md", "midad run"),
        ("cli/test.md", "midad test"),
        ("cli/build.md", "midad build"),
        ("cli/fmt.md", "midad fmt"),
        ("cli/new.md", "midad new"),
        ("cli/vendor.md", "midad vendor"),
        ("cli/ast.md", "midad ast"),
        ("cli/explain.md", "midad explain"),
        ("cli/spec.md", "midad spec"),
    ]),
    ("Releases", [("releases/index.md", "All releases")] + [
        (f"releases/{release_slug(r['version'])}.md", f"midad {r['version']}")
        for r in CHANGELOG_RELEASES
    ]),
    ("Status", [
        ("limits.md", "What does not work yet"),
        ("readiness.md", "Readiness score"),
        ("security.md", "What is checked, and what is not"),
    ]),
]

# The launch post is a page, not documentation: it is served at /launch/ and it is
# deliberately absent from the docs navigation, which describes the language.
LAUNCH = "launch.md"

GENERATED = {
    "reference/types.md", "reference/builtins.md", "reference/operators.md",
    "reference/layout.md", "reference/diagnostics.md", "cli/index.md",
    "limits.md", "readiness.md", "security.md", "releases/index.md",
    "blog/index.md", "changelog/index.md",
} | set(RELEASE_SOURCES)

# Pages that are a repository file rendered as it is. They are generated in the
# sense that the build writes them, but nothing came out of `midad spec`, so the
# caption says what the source really is.
REPO_DOCS = {"limits.md": "docs/LIMITS.md",
             "readiness.md": "docs/READINESS-SCORE.md",
             "security.md": "docs/SECURITY.md"}

def page_caption(src, generated):
    """Empty, because every generated page already says where it came from once.

    The build opens each page it writes with a banner: "generated" with the tool
    that wrote it, or "from the repository" with the file it rendered. A second
    line under the H1 said the same thing in different words on every reference
    page, so the caption is gone and the banner is the one place a reader is
    told.
    """
    return ""


# ---------------------------------------------------------------------------
# small helpers
# ---------------------------------------------------------------------------


def esc(text):
    return htmlmod.escape(text, quote=False)


def esc_attr(text):
    return htmlmod.escape(text, quote=True)


def slugify(text):
    out = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return out or "section"


def rel_href(src_path, target):
    """Link from one output page to another, both relative to site/docs/."""
    src_dir = pathlib.PurePosixPath(src_path).parent
    tgt = pathlib.PurePosixPath(target)
    rel = os.path.relpath(str(tgt), str(src_dir if str(src_dir) != "." else "."))
    return rel.replace(os.sep, "/")


# ---------------------------------------------------------------------------
# midad: the binary, and running things with it
# ---------------------------------------------------------------------------


class Midad:
    def __init__(self, path):
        self.path = path
        self.version = self._run(["--version"]).strip().splitlines()[0]

    def _run(self, args, **kw):
        p = subprocess.run([self.path] + args, capture_output=True, text=True, **kw)
        return p.stdout + p.stderr

    def spec(self):
        out = subprocess.run([self.path, "spec", "--json"], capture_output=True, text=True)
        if out.returncode != 0:
            sys.exit(f"`midad spec --json` failed: {out.stderr.strip()}")
        return json.loads(out.stdout)

    def explain(self):
        out = subprocess.run([self.path, "explain", "--json"], capture_output=True, text=True)
        if out.returncode != 0:
            sys.exit(f"`midad explain --json` failed: {out.stderr.strip()}")
        return json.loads(out.stdout)

    def usage(self):
        p = subprocess.run([self.path], capture_output=True, text=True)
        return p.stdout + p.stderr

    def run_file(self, args, cwd, timeout=60):
        p = subprocess.run([self.path, "run"] + list(args), cwd=cwd, capture_output=True,
                           text=True, timeout=timeout)
        return p.returncode, p.stdout, p.stderr

    def check_file(self, path, cwd):
        p = subprocess.run([self.path, "check", path], cwd=cwd, capture_output=True, text=True)
        return p.returncode, p.stdout + p.stderr

    def check_project(self, cwd):
        p = subprocess.run([self.path, "check", "."], cwd=cwd, capture_output=True, text=True)
        return p.returncode, p.stdout + p.stderr


# ---------------------------------------------------------------------------
# syntax highlighting for midad blocks (cosmetic; the code is escaped first)
# ---------------------------------------------------------------------------

KEYWORDS = {
    "let", "const", "function", "return", "if", "else", "while", "for", "in",
    "break", "continue", "true", "false", "null", "and", "or", "not", "par",
    "with", "type", "interface", "void",
}


def highlight(code):
    out = []
    i = 0
    n = len(code)
    while i < n:
        c = code[i]
        if c == '"':
            j = i + 1
            while j < n:
                if code[j] == "\\":
                    j += 2
                    continue
                if code[j] == '"':
                    j += 1
                    break
                j += 1
            out.append('<span class="s">' + esc(code[i:j]) + "</span>")
            i = j
        elif code.startswith("//", i):
            j = code.find("\n", i)
            j = n if j == -1 else j
            out.append('<span class="c">' + esc(code[i:j]) + "</span>")
            i = j
        elif c.isdigit():
            j = i
            while j < n and (code[j].isdigit() or code[j] == "."):
                j += 1
            out.append('<span class="n">' + esc(code[i:j]) + "</span>")
            i = j
        elif c.isalpha() or c == "_":
            j = i
            while j < n and (code[j].isalnum() or code[j] in "_."):
                j += 1
            word = code[i:j]
            if word in KEYWORDS:
                out.append('<span class="k">' + esc(word) + "</span>")
            elif word in ("string", "number", "float", "boolean", "list", "map",
                          "option", "result", "any", "fn"):
                out.append('<span class="t">' + esc(word) + "</span>")
            else:
                out.append(esc(word))
            i = j
        else:
            out.append(esc(c))
            i += 1
    return "".join(out)


LANGUAGE_CLASS = {
    "midad": "language-midad",
    "midad-run": "language-midad",
    "console": "language-console",
    "output": "language-text",
    "": "language-text",
}


def code_block(code, lang="", title=None, cls=""):
    """A fenced block, with the language on the <code> so a crawler can read it."""
    label = f'<div class="filename">{esc(title)}</div>' if title else ""
    body = highlight(code) if lang in ("midad", "midad-run") else esc(code)
    klass = "code" + (f" {cls}" if cls else "")
    language = LANGUAGE_CLASS.get(lang, f"language-{lang}")
    data_lang = esc_attr(lang or "text")
    return (f'<figure class="{klass}" data-lang="{data_lang}">{label}'
            f'<pre><code class="{language}">{body}</code></pre></figure>')


# ---------------------------------------------------------------------------
# markdown
# ---------------------------------------------------------------------------

FENCE = re.compile(r"^(`{3,})([^\n]*)\n(.*?)^\1[ \t]*$", re.S | re.M)


class Page:
    def __init__(self, src, ctx):
        self.src = src
        self.ctx = ctx
        self.title = ""
        self.description = ""
        self.raw = ""
        self.body_html = ""
        self.toc = ""
        self.headings = []
        self.examples = 0
        self.schema = ""        # frontmatter `schema:`; "faq" asks for FAQPage
        self.generated = False
        # an article: the date it was published here, the date it last changed,
        # its tags, and the dev.to copy that points back at this page
        self.date = ""
        self.updated = ""
        self.tags = []
        self.devto = ""
        self.lastmod = SITE_DATE
        self.crumbs_html = ""
        self.facts_html = ""
        self.ld = ""


class Builder:
    def __init__(self, midad, site_root, verbose=False):
        self.midad = midad
        self.root = pathlib.Path(site_root)   # the folder Pages serves
        self.out = self.root / "docs"         # the generated documentation
        self.verbose = verbose
        self.pages = {}          # src path -> Page
        self.code_rows = {}      # diagnostic code -> row from `midad explain --json`
        self.failures = []
        self.problems = []       # structural problems found in the pages we wrote
        self.pending_audit = []  # (page, html), checked once every page is written
        self.work_root = pathlib.Path(tempfile.mkdtemp(prefix="midad-docs-"))
        self.generated = {}

    # -- page collection ---------------------------------------------------

    def all_sources(self):
        """Every page the site has, in the order it is written."""
        sources = list(self.flat_nav()) + [(LAUNCH, "Launch"), ("blog/index.md", "Articles"),
                                           ("changelog/index.md", "Changelog")]
        return (sources
                + [(post["src"], post["title"]) for post in blog_posts()]
                + [(entry["src"], entry["title"]) for entry in changelog_entries()])

    def load_content(self):
        posts = blog_by_src()
        for src, _label in self.all_sources():
            if src in GENERATED:
                continue
            path = CONTENT / src
            if not path.exists():
                sys.exit(f"missing page source: {path}")
            page = Page(src, self)
            text = path.read_text()
            fm, body = split_frontmatter(text)
            # the version is written once, in the workspace Cargo.toml
            body = body.replace("{{version}}", VERSION)
            body = fill_archives(body)
            body = fill_wasm_size(body)
            page.title = fm.get("title", src)
            page.description = fm.get("description", "")
            page.schema = fm.get("schema", "")
            post = posts.get(src)
            if post:
                # the article's own frontmatter, which is also the only copy of
                # these facts: nothing downstream restates them
                page.title = post["title"]
                page.description = post["description"]
                page.date = post["date"]
                page.updated = post["updated"]
                page.tags = post["tags"]
                page.devto = post["devto"]
            # the layout renders the title as the page's only H1
            body = re.sub(r"^\s*# [^\n]*\n+", "", body, count=1)
            page.raw = body
            self.pages[src] = page

    def flat_nav(self):
        for _section, items in NAV:
            for src, label in items:
                yield src, label

    def nav_label(self, src):
        for _section, items in NAV:
            for s, label in items:
                if s == src:
                    return label
        return src

    # -- rendering ---------------------------------------------------------

    def render_page(self, page):
        work = self.work_root / (page.src.replace("/", "_").replace(".md", ""))
        work.mkdir(parents=True, exist_ok=True)
        page.work = work
        # The web library pages run their examples against the shipped modules, so
        # every module is in the working directory before the first fence runs and
        # the source can be shown after the example that used it.
        if page.src.startswith("web/"):
            for module in sorted(WEB_LIB.glob("*.md")):
                shutil.copy2(module, work / module.name)
        text, fragments = self.extract_blocks(page)
        md = markdown.Markdown(extensions=["extra", "sane_lists", "toc", "attr_list"],
                               extension_configs={"toc": {"permalink": False}})
        body = md.convert(text)
        page.headings = [(t["level"], t["name"], t["id"]) for t in md.toc_tokens if t["level"] <= 3]
        for idx, frag in enumerate(fragments):
            body = body.replace(f"<p>@@BLOCK{idx}@@</p>", frag).replace(f"@@BLOCK{idx}@@", frag)
        body = rewrite_links(body)
        page.body_html = body
        page.toc = build_toc(md.toc_tokens)

    def extract_blocks(self, page):
        # `page_md` and not `text`: every branch below reads and writes local
        # names, and one of them writing `text` silently replaced the page's
        # Markdown with a repository file, so the last line of this method
        # appended that file's tail to the page body.
        page_md = page.raw
        fragments = []
        out = []
        pos = 0
        pending_expect = None
        blocks = list(FENCE.finditer(page_md))
        idx = 0
        while idx < len(blocks):
            m = blocks[idx]
            out.append(page_md[pos:m.start()])
            info = m.group(2).strip()
            code = m.group(3)
            info_parts = info.split()
            kind = info_parts[0] if info_parts else ""
            arg = info_parts[1] if len(info_parts) > 1 else ""
            extra = info_parts[2] if len(info_parts) > 2 else ""

            if kind == "midad" and arg == "run":
                expect = None
                if idx + 1 < len(blocks) and blocks[idx + 1].group(2).strip() == "output":
                    expect = blocks[idx + 1].group(3)
                    idx += 1
                fragments.append(self.example_run(page, code, expect, name=extra if extra.endswith(".md") else None))
            elif kind == "midad" and arg == "error":
                expect = None
                if idx + 1 < len(blocks) and blocks[idx + 1].group(2).strip() == "output":
                    expect = blocks[idx + 1].group(3)
                    idx += 1
                fragments.append(self.example_error(page, code, expect, extra if extra.endswith(".md") else None))
            elif kind == "midad" and arg == "cmd":
                cli_args = info[len("midad cmd"):].strip().split()
                # `midad cmd report.md report notes.txt` names the program the way
                # `midad run` does, so the frame shows the file a reader would
                # have; with no leading .md the block keeps the numbered name.
                name = None
                if cli_args and cli_args[0].endswith(".md"):
                    name, cli_args = cli_args[0], cli_args[1:]
                expect = None
                if idx + 1 < len(blocks) and blocks[idx + 1].group(2).strip() == "output":
                    expect = blocks[idx + 1].group(3)
                    idx += 1
                fragments.append(self.example_run(page, code, expect, cli_args=cli_args, name=name,
                                                  label=(f"midad run {' '.join([name] + cli_args)}" if name else None),
                                                  reuse=bool(name) and not code.strip()))
            elif kind == "midad" and arg in ("project", "project-run"):
                expect = None
                if idx + 1 < len(blocks) and blocks[idx + 1].group(2).strip() == "output":
                    expect = blocks[idx + 1].group(3)
                    idx += 1
                fragments.append(self.example_project(page, code, expect, arg == "project-run"))
            elif kind == "midad" and arg.startswith("check"):
                code_expected = arg.split(":", 1)[1] if ":" in arg else None
                fragments.append(self.example_check(page, code, code_expected,
                                                    name=extra if extra.endswith(".md") else None))
            elif kind == "midad" and arg == "serve":
                expect = None
                requests = None
                if idx + 1 < len(blocks) and blocks[idx + 1].group(2).strip() == "requests":
                    requests = blocks[idx + 1].group(3)
                    idx += 1
                if idx + 1 < len(blocks) and blocks[idx + 1].group(2).strip() == "output":
                    expect = blocks[idx + 1].group(3)
                    idx += 1
                repo = extra if extra.endswith(".md") and "/" in extra else None
                # A bare .md after `serve` names the program the way a reader
                # would save it; a path with a slash is a repository file.
                served_as = extra if extra.endswith(".md") and "/" not in extra else None
                fragments.append(self.example_serve(page, code, requests, expect,
                                                    repo_file=repo, name=served_as))
            elif kind == "lib":
                # A file from this repository, copied into the example's working
                # directory and shown exactly as it ships. The web library pages
                # use it so the module a reader sees is the module the examples
                # ran, not a second copy that can drift from it.
                src = ROOT / arg
                if not src.is_file():
                    fragments.append(self.fail(page, f"no such repository file: {arg}"))
                else:
                    # The repository file's own text, never `page_md`: writing it
                    # into a name this method later slices put the file's tail into
                    # the page body (issue #14).
                    source = src.read_text()
                    (page.work / src.name).write_text(source)
                    fragments.append(code_block(source, "midad", title=arg))
            elif kind == "file":
                name = arg
                target = page.work / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(code)
                fragments.append(code_block(code, "midad", title=name))
            elif kind == "output":
                fragments.append(f'<figure class="output"><div class="label">output</div><pre><code class="language-text">{esc(code.rstrip())}</code></pre></figure>')
            elif kind == "console":
                fragments.append(code_block(code, "console", cls="console"))
            elif kind in ("midad",):
                fragments.append(code_block(code, "midad"))
            else:
                fragments.append(code_block(code, kind, cls="plain"))
            out.append(f"\n\n@@BLOCK{len(fragments) - 1}@@\n\n")
            pos = blocks[idx].end()
            idx += 1
        out.append(page_md[pos:])
        return "".join(out), fragments

    # -- examples ----------------------------------------------------------

    def fail(self, page, message):
        self.failures.append(f"{page.src}: {message}")
        return f'<div class="example-error">example failed: {esc(message)}</div>'

    def example_run(self, page, code, expect, cli_args=None, name=None, label=None, reuse=False):
        page.examples += 1
        name = name or f"snippet-{page.examples}.md"
        target = page.work / name
        # A named block with no body runs the file the page already wrote, so a
        # second command against the same program does not paste it again.
        if not reuse:
            target.write_text(code)
        try:
            rc, out, err = self.midad.run_file([name] + list(cli_args or []), page.work)
        except subprocess.TimeoutExpired:
            return self.fail(page, f"{name}: timed out")
        shown = code_block(code, "midad-run", title=name) if code.strip() else ""
        if rc != 0:
            return shown + self.fail(page, f"{name} exited {rc}:\n{err.strip()[:800]}")
        got = normalize(out)
        if expect is not None:
            want = normalize(expect)
            if got != want:
                return shown + self.fail(
                    page, f"{name}: output does not match the page.\n--- expected ---\n{want}\n--- actual ---\n{got}")
        label = label or ("output" if expect is not None else "output (checked by the build)")
        return (shown + f'<figure class="output"><div class="label">{esc(label)}</div>'
                f'<pre><code class="language-text">{esc(got)}</code></pre></figure>')

    def example_error(self, page, code, expect, name=None):
        page.examples += 1
        name = name or f"error-{page.examples}.md"
        (page.work / name).write_text(code)
        try:
            rc, out, err = self.midad.run_file([name], page.work)
        except subprocess.TimeoutExpired:
            return self.fail(page, f"{name}: timed out")
        shown = code_block(code, "midad-run", title=name)
        if rc == 0:
            return shown + self.fail(page, f"{name}: expected a runtime error, but it exited 0 with:\n{out.strip()[:400]}")
        got = normalize(err or out)
        if expect is not None:
            want = normalize(expect)
            if want not in got:
                return shown + self.fail(page, f"{name}: the runtime error does not match.\n--- expected (contained) ---\n{want}\n--- actual ---\n{got}")
        return shown + ('<figure class="output"><div class="label">midad run (exit ' + str(rc) + ')</div>'
                        f'<pre><code class="language-text">{esc(got)}</code></pre></figure>')

    def example_project(self, page, code, expect, run):
        page.examples += 1
        (page.work / "main.md").write_text(code)
        shown = code_block(code, "midad-run", title="main.md")
        if run:
            try:
                rc, out, err = self.midad.run_file(["."], page.work)
            except subprocess.TimeoutExpired:
                return shown + self.fail(page, "`midad run .` timed out")
            if rc != 0:
                return shown + self.fail(page, f"`midad run .` exited {rc}:\n{err.strip()[:800]}")
            got = normalize(out)
            if expect is not None and got != normalize(expect):
                return shown + self.fail(page, f"`midad run .` output does not match.\n--- expected ---\n{normalize(expect)}\n--- actual ---\n{got}")
            return shown + ('<figure class="output"><div class="label">midad run .</div>'
                            f'<pre><code class="language-text">{esc(got)}</code></pre></figure>')
        rc, out = self.midad.check_project(page.work)
        out = out.replace(str(page.work) + "/", "").replace(str(page.work), ".")
        if rc != 0:
            return shown + self.fail(page, f"`midad check .` failed:\n{out.strip()[:1200]}")
        return shown + ('<figure class="output"><div class="label">midad check .</div>'
                        '<pre><code class="language-text">ok</code></pre></figure>')

    def example_check(self, page, code, expected_code, name=None):
        page.examples += 1
        name = name or f"check-{page.examples}.md"
        target = page.work / name
        target.write_text(code)
        rc, out = self.midad.check_file(name, page.work)
        out = out.replace(str(page.work) + "/", "").replace(str(page.work), ".")
        shown = code_block(code, "midad-run", title=name)
        if expected_code is None:
            if rc != 0:
                return shown + self.fail(page, f"{name}: expected a clean check, got:\n{out.strip()[:800]}")
            return shown + ('<figure class="output"><div class="label">midad check</div>'
                            f'<pre><code class="language-text">{esc(name)}: ok</code></pre></figure>')
        warning = expected_code.startswith("W")
        if warning and rc != 0:
            return shown + self.fail(page, f"{name}: expected warning {expected_code} with exit 0, got exit {rc}:\n{out.strip()[:800]}")
        if not warning and rc == 0:
            return shown + self.fail(page, f"{name}: expected {expected_code}, but the check passed")
        if expected_code not in out:
            return shown + self.fail(page, f"{name}: expected {expected_code}, got:\n{out.strip()[:800]}")
        first = next((ln.strip() for ln in out.splitlines() if expected_code in ln), expected_code)
        label = "midad check (warning)" if warning else "midad check"
        return shown + (f'<figure class="output"><div class="label">{label}</div>'
                        f'<pre><code class="language-text">{esc(first)}</code></pre></figure>')

    def example_serve(self, page, code, requests, expect, repo_file=None, name=None):
        page.examples += 1
        name = name or f"serve-{page.examples}.md"
        target = page.work / name
        if repo_file:
            source = ROOT / repo_file
            if not source.is_file():
                return self.fail(page, f"no such repository file: {repo_file}")
            text = source.read_text()
            shown = code_block(text, "midad-run", title=repo_file)
        else:
            text = code
            shown = code_block(code, "midad-run", title=name)
        target.write_text(text)
        m = re.search(r'listen:\s*\["([^"]+)"\]', text)
        if not m:
            return shown + self.fail(page, f"{name}: a served example must grant listen: [\"127.0.0.1:PORT\"]")
        addr = m.group(1)
        host, port = addr.rsplit(":", 1)
        lines = []
        proc = subprocess.Popen([self.midad.path, "run", name, "--listen", addr],
                                cwd=page.work, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True)
        try:
            started = wait_for_port(host, int(port), 20)
            if not started:
                return shown + self.fail(page, f"{name}: the server did not start on {addr}")
            for line in (requests or "").strip().splitlines():
                if not line.strip():
                    continue
                if line.startswith("midad "):
                    # `midad report.md remote`: run a program in this page's
                    # working directory while the server is up. That is the only
                    # way an HTTP client example is executed rather than shown:
                    # a client needs a server in the same second, and pointing
                    # one at a public URL would make the build depend on someone
                    # else's host.
                    cli = line.split()[1:]
                    try:
                        rc, out, err = self.midad.run_file(cli, page.work)
                    except subprocess.TimeoutExpired:
                        lines.append(f"$ midad run {' '.join(cli)} -> timed out")
                        continue
                    text = normalize(out if rc == 0 else (err or out))
                    lines.append(f"$ midad run {' '.join(cli)}\n{text}")
                    continue
                parts = line.split(None, 2)
                method, path = parts[0], parts[1]
                body = None
                content_type = None
                if len(parts) > 2:
                    rest = parts[2]
                    if rest.startswith("file "):
                        # `file FIELD NAME BYTES`: a multipart body carrying one
                        # file part, so a page can exercise `upload` for real.
                        # BYTES is written literally and cannot contain a space.
                        _, field, filename, payload = rest.split(None, 3)
                        boundary = "midad-example-boundary"
                        body = (
                            f"--{boundary}\r\n"
                            f'Content-Disposition: form-data; name="{field}"; filename="{filename}"\r\n'
                            "Content-Type: application/octet-stream\r\n\r\n"
                            f"{payload}\r\n"
                            f"--{boundary}--\r\n"
                        ).encode()
                        content_type = f"multipart/form-data; boundary={boundary}"
                    else:
                        body = rest.encode()
                        content_type = "application/json"
                req = urllib.request.Request(f"http://{addr}{path}", data=body, method=method)
                if content_type is not None:
                    req.add_header("content-type", content_type)
                try:
                    with urllib.request.urlopen(req, timeout=10) as r:
                        status, payload = r.status, r.read().decode()
                except urllib.error.HTTPError as e:
                    status, payload = e.code, e.read().decode()
                except urllib.error.URLError as e:
                    status, payload = 0, f"request failed: {e.reason}"
                lines.append(f"{method} {path} -> {status} {payload.strip()}")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        got = "\n".join(lines)
        if expect is not None and normalize(got) != normalize(expect):
            return shown + self.fail(page, f"{name}: responses do not match the page.\n--- expected ---\n{normalize(expect)}\n--- actual ---\n{got}")
        return shown + ('<figure class="output"><div class="label">requests and responses</div>'
                        f'<pre><code class="language-text">{esc(got)}</code></pre></figure>')

    # -- generated pages ---------------------------------------------------

    def build_generated(self):
        spec = self.midad.spec()
        codes = self.midad.explain()
        self.code_rows = {row["code"]: row for row in codes["codes"]}
        self.generated["reference/types.md"] = page_types(spec)
        self.generated["reference/builtins.md"] = page_builtins(spec)
        self.generated["reference/operators.md"] = page_operators(spec)
        self.generated["reference/layout.md"] = page_layout(spec)
        self.generated["reference/diagnostics.md"] = page_diagnostics(codes)
        self.generated["cli/index.md"] = page_cli(self.midad.usage())
        self.generated["limits.md"] = page_limits(ROOT / "docs" / "LIMITS.md", codes, spec)
        self.generated["security.md"] = page_security(ROOT / "docs" / "SECURITY.md")
        self.generated["readiness.md"] = page_repo_doc(
            ROOT / "docs" / "READINESS-SCORE.md", "docs/READINESS-SCORE.md")
        self.generated["releases/index.md"] = page_releases(CHANGELOG_RELEASES)
        self.generated["blog/index.md"] = page_blog_index(blog_posts())
        self.generated["changelog/index.md"] = page_changelog_index(changelog_entries())
        for release in CHANGELOG_RELEASES:
            self.generated[f"releases/{release_slug(release['version'])}.md"] = page_release(release)
        for row in codes["codes"]:
            self.generated[f"reference/diagnostics/{row['code']}.md"] = page_one_code(row, codes)

    # -- writing -----------------------------------------------------------

    def write_site(self):
        if self.out.exists():
            shutil.rmtree(self.out)
        self.out.mkdir(parents=True)
        # The assets have to land where Pages actually serves them: the app's
        # own public directory, which the Angular build copies to the root of
        # the artifact. Writing them under the static tree alone left every
        # /assets/ URL - the og:image in every page head among them - a 404 on
        # the live site.
        shutil.copytree(ASSETS, self.out / "assets", dirs_exist_ok=True)
        shutil.copytree(ASSETS, PUBLIC / "assets", dirs_exist_ok=True)

        pages = []
        for src, label in self.all_sources():
            if src in self.generated:
                page = Page(src, self)
                page.title = self.generated_title(src)
                page.body_html = rewrite_links(self.generated[src])
                page.description = self.generated_description(src)
                page.headings, page.toc, page.body_html = toc_from_generated_html(page.body_html)
                page.generated = True
            else:
                page = self.pages[src]
            pages.append(page)

        # one page per diagnostic code, not in the sidebar but linked from the index
        for src, body in self.generated.items():
            if not src.startswith("reference/diagnostics/"):
                continue
            code = src.rsplit("/", 1)[1][:-3]
            row = self.code_rows.get(code, {})
            page = Page(src, self)
            page.title = code
            page.body_html = rewrite_links(body)
            # Every other generated page gets its table of contents here, in the
            # same pass that rewrites its headings; this loop is the one place a
            # generated page is built without it, and it is why a code page with
            # three sections shipped an empty On this page list.
            page.headings, page.toc, page.body_html = toc_from_generated_html(page.body_html)
            page.generated = True
            page.description = code_description(code, row)
            pages.append(page)

        search = []
        for page in pages:
            self.prepare(page)
            if page.src == LAUNCH:
                out_path = self.root / "launch" / "index.html"
            else:
                out_path = self.out / (page.src[:-3] + ".html")
            out_path.parent.mkdir(parents=True, exist_ok=True)
            html = self.layout(page)
            out_path.write_text(html)
            self.pending_audit.append((page, html))
            search.append(search_entry(page, self.section_of(page.src)))

        # every page is on disk now, so a link can be checked against its target
        for page, html in self.pending_audit:
            self.audit(page, html)

        write_search(self.out, search)
        self.search = search
        self.write_app_content(pages)
        self.write_landing_updates()
        self.write_landing_archives()
        self.write_app_landing()
        (self.out / "404.html").write_text(self.not_found())
        self.search = search
        self.write_root_files(pages)
        return pages

    def write_app_content(self, pages):
        """site.json: what the Angular layer prerenders from. Generated, not committed."""
        order = [src for _section, items in NAV for src, _label in items]
        labels = {src: label for _section, items in NAV for src, label in items}

        def route_of(src):
            return "/docs" if src == "index.md" else "/docs/" + src[:-3]

        def neighbour(src, step):
            if src not in order:
                return None
            i = order.index(src) + step
            if i < 0 or i >= len(order):
                return None
            other = order[i]
            return {"href": app_route_of(other), "label": labels[other]}

        out = {}
        for page in pages:
            route = app_route_of(page.src)
            article = re.search(r"<article[^>]*>(.*)</article>", page.body_html, re.S)
            body = article.group(1) if article else page.body_html
            body = re.sub(r"^\s*<h1[^>]*>.*?</h1>", "", body, count=1, flags=re.S)
            out[route] = {
                "route": route,
                "src": page.src,
                "title": page.title,
                "description": page.description,
                "canonical": app_url(route),
                "section": self.section_of(page.src),
                "generated": bool(getattr(page, "generated", False)),
                "caption": page_caption(page.src, bool(getattr(page, "generated", False))),
                "crumbs": app_crumbs(page.crumbs_html),
                "toc": emit_app.toc_of(page.toc),
                "blocks": app_blocks(emit_app.blocks_of(body), page.src),
                "jsonld": app_jsonld(page.ld),
                # the head the app writes: a section index is a website, a page of
                # content is an article, and an article carries its own dates
                "ogType": "website" if page.src in ("index.md", LAUNCH, "blog/index.md", "changelog/index.md") else "article",
                "fullTitle": (f"{page.title} - midad" if (is_blog(page.src) or is_changelog(page.src))
                              else f"{page.title} - midad docs"),
                "published": page.date or None,
                "modified": (page.updated or page.date) or None,
                "prev": neighbour(page.src, -1),
                "next": neighbour(page.src, 1),
            }

        all_routes = [app_route_of(p.src) for p in pages]
        data = {
            "version": VERSION,
            "nav": [{"title": section,
                     "items": [{"href": app_route_of(src), "label": label} for src, label in items]}
                    for section, items in NAV],
            "pages": out,
            "search": self.search,
            "prerender": ["/"] + all_routes,
        }
        target = APP_CONTENT / "site.json"
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")))

        # one file per page, so the app loads a page and not the whole site
        pages_dir = APP_CONTENT / "pages"
        if pages_dir.exists():
            shutil.rmtree(pages_dir)
        pages_dir.mkdir(parents=True)
        for route, page in out.items():
            name = app_page_name(page["src"])
            (pages_dir / f"{name}.json").write_text(
                json.dumps(page, ensure_ascii=False, separators=(",", ":")))
        (APP_CONTENT / "nav.json").write_text(
            json.dumps({"version": VERSION, "nav": data["nav"]},
                       ensure_ascii=False, separators=(",", ":")))

        # every page is a route. Each one resolves its own data, so a page carries
        # its own content and the bundle never holds the whole site.
        routes = [
            "  { path: '', loadComponent: () => import('../app/pages/landing/landing')"
            ".then(m => m.Landing), data: { route: '/' } },"
        ] + [
            f"  {{ path: '{r.strip('/')}', loadComponent: () => import('../app/pages/doc-page/doc-page')"
            f".then(m => m.DocPage), resolve: {{ page: pageResolver }}, data: {{ route: '{r}' }} }},"
            for r in all_routes
        ]
        (APP_CONTENT / "routes.generated.ts").write_text(
            "// generated by website/build.py; do not edit\n"
            "import { Routes } from '@angular/router';\n"
            "import { pageResolver } from '../app/pages/doc-page/doc-page';\n\n"
            "export const APP_ROUTES: Routes = [\n" + "\n".join(routes) + "\n];\n")

        # the pages the app imports: a static import per route, so each prerendered
        # page ships with its own data and nothing else
        names = [app_page_name(p.src) for p in pages]
        entries = "\n".join(
            f"  '{name}': () => import('./pages/{name}.json')," for name in names)
        (APP_CONTENT / "pages.generated.ts").write_text(
            "// generated by website/build.py; do not edit\n"
            "// one loader per page, so a route ships its own content and nothing else\n"
            "export const PAGE_LOADERS: Record<string, () => Promise<{ default: unknown }>> = {\n"
            + entries
            + "\n};\n")

        # the search index is served from the app root, with the app's URLs in it:
        # a hit has to land on a route the app actually serves, not on a .html file
        public = APP_DIR / "public"
        public.mkdir(parents=True, exist_ok=True)

        def app_hits(rows):
            for row in rows:
                url = row.get("u") or ""
                url = url[:-5] if url.endswith(".html") else url
                if url.startswith("releases/") or url.startswith("blog/"):
                    row["u"] = "/" + url.rstrip("/") + "/"
                else:
                    row["u"] = "/docs/" if url in ("", "index") else "/docs/" + url.rstrip("/") + "/"
            return rows

        (public / "search-index.json").write_text(json.dumps(
            app_hits(json.loads((self.out / "search-index.json").read_text())),
            ensure_ascii=False, separators=(",", ":")))
        if (public / "search").exists():
            shutil.rmtree(public / "search")
        (public / "search").mkdir(parents=True)
        for shard in sorted((self.out / "search").glob("*.json")):
            rows = app_hits(json.loads(shard.read_text()))
            (public / "search" / shard.name).write_text(json.dumps(
                rows, ensure_ascii=False, separators=(",", ":")))
        return data

    def write_landing_updates(self):
        """The closing note on the landing page: the last three releases."""
        write_landing_updates()

    def write_landing_archives(self):
        """The landing page's archive line, filled from the release workflow."""
        write_landing_archives()

    def write_app_landing(self):
        """The landing page, cut into the pieces the Angular landing renders."""
        data = emit_app.landing_of((SITE_ROOT / "landing.html").read_text())
        data["version"] = VERSION
        data["updates"] = {"items": updates_of(), "more": "/releases/"}
        target = APP_CONTENT / "landing.json"
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")))

    def prepare(self, page):
        """Everything the head and the crawler files need, before the page is laid out."""
        if not page.description:
            page.description = make_description(first_paragraph(page.body_html))
        if len(page.description) > 200:
            page.description = make_description(page.description)
        page.lastmod = SITE_DATE
        if is_changelog(page.src) and page.date:
            page.lastmod = page.date
        if is_blog(page.src):
            # an article's lastmod is the day it changed, not the day the language
            # last shipped: a sitemap that says every page moved on release day is
            # telling a crawler something that is not true
            page.lastmod = ((blog_posts()[0]["updated"] if blog_posts() else SITE_DATE)
                            if page.src == "blog/index.md" else (page.updated or page.date))
        url = page_url(page.src)
        page.crumbs_html = breadcrumb_html(self.breadcrumbs(page.src), url)
        if is_reference(page.src):
            page.facts_html = facts_block()
        page.ld = json.dumps(jsonld(self, page), indent=1)



    def write_root_files(self, pages):
        # /ar/ is a committed page, like the landing, so the build names it here
        # rather than rendering it; the sitemap and the audit read this list.
        urls = ([(SITE_URL + "/", SITE_DATE), (SITE_URL + "/ar/", SITE_DATE)]
                + [(page_url(p.src), p.lastmod) for p in pages])
        (self.root / "sitemap.xml").write_text(sitemap_xml(urls))
        self.write_indexnow_key()
        (self.root / "robots.txt").write_text(robots_txt())
        (self.root / "llms.txt").write_text(llms_txt(pages))
        (self.root / "llms-full.txt").write_text(llms_full(self, pages))
        self.write_app_crawler_files()

    def write_indexnow_key(self):
        """The IndexNow key file, at the root of the site it belongs to.

        The key is one line in website/indexnow.txt, committed once: the file
        the crawler fetches has to answer the same key across deploys, so it is
        copied from the repository and never generated here.
        """
        source = ROOT / "website" / "indexnow.txt"
        if not source.exists():
            return
        key = source.read_text().strip()
        if not key:
            return
        (self.root / f"{key}.txt").write_text(key)
        public = APP_DIR / "public"
        public.mkdir(parents=True, exist_ok=True)
        (public / f"{key}.txt").write_text(key)

    def write_app_crawler_files(self):
        """The same crawler files, in the URL shape the app serves.

        They are derived from the ones above rather than written twice, so a
        sitemap entry and a canonical cannot drift apart: same source, one
        substitution.
        """
        public = APP_DIR / "public"
        public.mkdir(parents=True, exist_ok=True)

        def app_shape(text):
            text = re.sub(r'(https://midad\.dev/docs/[^)"<\s]*?)\.html',
                          r'\1/', text)
            # a page named index is its directory's URL, not a child of it
            text = text.replace("/index/", "/")
            # the static tree keeps releases under docs/; the app serves them at the root
            return text.replace("/docs/releases/", "/releases/")

        for name in ("sitemap.xml", "robots.txt", "llms.txt", "llms-full.txt"):
            source = self.root / name
            if source.exists():
                (public / name).write_text(app_shape(source.read_text()))

        # The Arabic page is committed beside the landing, and the app is what
        # GitHub Pages serves, so it has to ship through public/ as well.
        arabic = SITE_ROOT / "ar" / "index.html"
        if arabic.exists():
            (public / "ar").mkdir(parents=True, exist_ok=True)
            shutil.copy2(arabic, public / "ar" / "index.html")

    def audit(self, page, html):
        """The gate: a page that is missing its crawler pieces fails the build."""
        for problem in audit_page(page, html):
            self.problems.append(problem)
        here = pathlib.PurePosixPath(page.src[:-3] + ".html").parent
        for href in re.findall(r'href="([^"]+)"', html):
            if href.startswith(("http://", "https://", "#", "mailto:", "data:", "/")):
                continue
            path = href.split("#")[0]
            if not path:
                continue
            target = posixpath.normpath((here / path).as_posix())
            if not (self.out / target).exists():
                self.problems.append(
                    f"docs/{page.src[:-3]}.html: the link {href} has no file at docs/{target}")

    def breadcrumbs(self, src):
        if src == LAUNCH:
            return [("midad", SITE_URL + "/"), ("Launch", None)]
        if is_changelog(src):
            trail = [("midad", SITE_URL + "/"), ("Changelog", SITE_URL + "/changelog/")]
            if src == "changelog/index.md":
                return trail
            page = self.pages.get(src)
            return trail + [(page.title if page else src, None)]
        if is_blog(src):
            trail = [("midad", SITE_URL + "/"), ("Articles", SITE_URL + "/blog/")]
            if src == "blog/index.md":
                return trail
            page = self.pages.get(src)
            trail.append((page.title if page else src, None))
            return trail
        if src.startswith("releases/"):
            trail = [("midad", SITE_URL + "/"), ("Releases", SITE_URL + "/releases/")]
            if src == "releases/index.md":
                return trail
            for release in CHANGELOG_RELEASES:
                if src == f"releases/{release_slug(release['version'])}.md":
                    trail.append((f"midad {release['version']}", None))
            return trail
        trail = [("midad", SITE_URL + "/"), ("Docs", DOCS_URL + "/")]
        if src.startswith("reference/diagnostics/"):
            trail.append(("Reference", f"{DOCS_URL}/reference/index.html"))
            trail.append(("Diagnostic codes", f"{DOCS_URL}/reference/diagnostics.html"))
            trail.append((src.rsplit("/", 1)[1][:-3], None))
            return trail
        if src == "index.md":
            return trail
        section, first = self.section_and_first(src)
        if src.rsplit("/", 1)[-1] == "index.md":
            trail.append((section, None))
        else:
            trail.append((section, f"{DOCS_URL}/{first[:-3]}.html"))
            trail.append((self.nav_label(src), None))
        return trail

    def section_and_first(self, src):
        for section, items in NAV:
            for s, _label in items:
                if s == src:
                    return section, items[0][0]
        return "Reference", "reference/index.md"

    def section_of(self, src):
        if src == LAUNCH:
            return "Launch"
        if is_changelog(src):
            return "Changelog"
        if is_blog(src):
            return "Blog"
        for section, items in NAV:
            for s, _label in items:
                if s == src:
                    return section
        return "Reference"

    def generated_title(self, src):
        if src == "blog/index.md":
            return "Articles"
        if src == "changelog/index.md":
            return "Changelog"
        if src == "releases/index.md":
            return "Releases"
        if src.startswith("releases/"):
            for release in CHANGELOG_RELEASES:
                if src == f"releases/{release_slug(release['version'])}.md":
                    return f"midad {release['version']}"
        return {
            "reference/types.md": "Types",
            "reference/builtins.md": "Builtins",
            "reference/operators.md": "Operators",
            "reference/layout.md": "Layout rules",
            "reference/diagnostics.md": "Diagnostic codes",
            "cli/index.md": "Command overview",
            "limits.md": "What does not work yet",
            "readiness.md": "Readiness score",
            "security.md": "What is checked, and what is not",
        }[src]

    def generated_description(self, src):
        if src == "changelog/index.md":
            return ("What changed in midad, newest first: one entry per change a reader can "
                    "act on, saying what changed, why it matters and what to do about it.")
        if src == "blog/index.md":
            return ("Writing about how midad is built: one article per decision that was hard, "
                    "each with the code it was made in and what it does not prove.")
        if src == "releases/index.md":
            return (f"Every midad release, newest first: {', '.join(r['version'] for r in CHANGELOG_RELEASES)}, "
                    "each with its date, its install command and its changelog entry.")
        if src.startswith("releases/"):
            for release in CHANGELOG_RELEASES:
                if src == f"releases/{release_slug(release['version'])}.md":
                    return (f"Everything midad {release['version']} changed on {release['date']}, "
                            "as CHANGELOG.md records it, and how to install that version.")
        return {
            "reference/types.md": "Every type the checker accepts, from midad spec.",
            "reference/builtins.md": "Every builtin, its parameter sets and its return type, from midad spec.",
            "reference/operators.md": "The operators that differ from other languages, from midad spec.",
            "reference/layout.md": "The project layout midad enforces, from midad spec.",
            "reference/diagnostics.md": "Every diagnostic code, from midad explain.",
            "cli/index.md": "Every midad subcommand, the flags each one takes, and the exit codes the binary returns.",
            "limits.md": "The honest list of what midad does not do yet, rendered from docs/LIMITS.md.",
            "readiness.md": "One 0-100 score for how ready midad is to launch: six dimensions with published criteria, and the measurement behind every point.",
            "security.md": "The security record: what is checked and how, what three pinned releases did when they were run, and what has not been checked at all, rendered from docs/SECURITY.md.",
        }[src]

    def layout(self, page):
        src = page.src
        sidebar = []
        for section, items in NAV:
            links = []
            for s, label in items:
                href = rel_href(src, s[:-3] + ".html")
                cls = ' class="current"' if s == src else ""
                links.append(f'<li><a href="{href}"{cls}>{esc(label)}</a></li>')
            sidebar.append(f'<div class="group"><div class="group-title">{esc(section)}</div><ul>' + "".join(links) + "</ul></div>")
        prev_next = self.prev_next(src)
        edit = None if page.generated else f"{REPO}/blob/main/website/content/{src}"
        edit_html = f'<a href="{edit}">Edit this page</a>' if edit else '<span class="generated">Generated from the compiler</span>'
        # A page rendered from a repository file is not generated from the
        # spec, and saying so would be a false claim in public. Its source is
        # the file itself, so the caption and the edit link both name it.
        caption = page_caption(src, page.generated)
        gen_caption = f'<p class="gen-caption">{caption}</p>' if caption else ""
        repo_doc = REPO_DOCS.get(src)
        if repo_doc:
            edit_html = f'<a href="{REPO}/blob/main/{repo_doc}">Edit this page</a>'
        title = esc(page.title)
        desc = esc_attr(page.description)
        url = page_url(src)
        # The page's name in a browser tab, in a share card and in a search result
        # is one string, computed once: an article is its own title, because a
        # reader who sees "- midad docs" on a dev.to copy has been told the wrong
        # site, and the docs are "- midad docs" because that is what they are.
        full_title = (f"{page.title} - midad"
                      if (is_blog(src) or is_changelog(src))
                      else f"{page.title} - midad docs")
        og_type = "website" if src in ("index.md", LAUNCH, "blog/index.md", "changelog/index.md") else "article"
        article_meta = ""
        if (is_blog(src) or is_changelog(src)) and page.date:
            article_meta = (f'\n    <meta property="article:published_time" content="{page.date}">'
                            f'\n    <meta property="article:modified_time" content="{page.updated or page.date}">')
            if page.tags:
                article_meta += "".join(
                    f'\n    <meta property="article:tag" content="{esc_attr(tag)}">'
                    for tag in page.tags)
        facts = page.facts_html
        limits_note = ("" if src in ("limits.md", "readiness.md") else
                       '<aside class="limits-note">This page describes what works. '
                       f'What does not work yet is on <a href="{rel_href(src, "limits.html")}">'
                       'one page</a>.</aside>')
        return f"""<!doctype html>
    <html lang="en">
    <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{full_title}</title>
    <meta name="description" content="{desc}">
    <link rel="canonical" href="{url}">
    <meta property="og:type" content="{og_type}">
    <meta property="og:site_name" content="midad">
    <meta property="og:title" content="{full_title}">
    <meta property="og:description" content="{desc}">
    <meta property="og:url" content="{url}">
    <meta property="og:image" content="{LOGO}">
    <meta property="og:image:alt" content="midad">
    <meta property="og:image:width" content="1200">
    <meta property="og:image:height" content="630">
    <meta name="twitter:card" content="summary_large_image">
    <meta name="twitter:title" content="{full_title}">
    <meta name="twitter:description" content="{desc}">
    <meta name="twitter:image" content="{LOGO}">
    <meta name="twitter:image:alt" content="midad">{article_meta}
    <link rel="preload" href="{rel_href(src, 'assets/fonts/plex-sans-var.woff2')}" as="font" type="font/woff2" crossorigin>
    <link rel="stylesheet" href="{rel_href(src, 'assets/docs.css')}">
    <link rel="icon" type="image/png" sizes="32x32" href="{rel_href(src, 'assets/favicon-32.png')}">
    <link rel="icon" type="image/png" sizes="16x16" href="{rel_href(src, 'assets/favicon-16.png')}">
    <link rel="apple-touch-icon" href="{rel_href(src, 'assets/apple-touch-icon.png')}">
    <meta name="color-scheme" content="light dark">
    <meta name="theme-color" content="#fbfaf6" media="(prefers-color-scheme: light)">
    <meta name="theme-color" content="#101214" media="(prefers-color-scheme: dark)">
    <script>try{{var t=localStorage.getItem("midad-theme");if(t==="dark"||t==="light")document.documentElement.dataset.theme=t;}}catch(e){{}}</script>
    <script type="application/ld+json">
    {page.ld}
    </script>
    </head>
    <body>
    <header class="top">
      <div class="top-inner">
    <a class="brand" href="{rel_href(src, 'index.html')}">{WORDMARK}<span class="docs">docs</span></a>
    <input id="q" type="search" placeholder="Search the docs" autocomplete="off"
           spellcheck="false" role="combobox" aria-expanded="false" aria-controls="results"
           aria-autocomplete="list" aria-label="Search the docs">
    <nav class="top-links" aria-label="Project">
      <a href="{SITE_URL}/">Home</a>
      <a href="{SITE_URL}/changelog/">Changelog</a>
      <a href="{SITE_URL}/blog/">Articles</a>
      <a href="{REPO}">GitHub</a>
      <a href="{RELEASES}">Releases</a>
    </nav>
    <button class="theme" id="theme" type="button" aria-label="Switch between light and dark">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 3v18" /><path d="M12 3a9 9 0 0 1 0 18" fill="currentColor" stroke="none"/></svg>
    </button>
      </div>
      <div id="results" class="results" role="listbox" aria-label="Search results" hidden></div>
    </header>
    <div class="shell">
      <details class="nav" id="nav" open>
    <summary><span>Documentation menu</span></summary>
    <aside class="side">{''.join(sidebar)}</aside>
      </details>
      <main id="main">
    {page.crumbs_html}
    <article>
      <h1>{title}</h1>
      {gen_caption}
      {page.body_html}
      {facts}
    </article>
    {limits_note}
    <nav class="pager" aria-label="Previous and next page">{prev_next}</nav>
    <footer>
      <span>midad {esc(VERSION)} &middot; MIT</span>
      {edit_html}
      <a href="{REPO}/blob/main/docs/LIMITS.md">Known limits</a>
      <a href="{rel_href(src, 'security.html')}">Security record</a>
    </footer>
      </main>
    {page.toc}
    </div>
    <script src="{rel_href(src, 'assets/docs.js')}"></script>
    </body>
    </html>
    """

    def prev_next(self, src):
        flat = [s for s, _ in self.flat_nav()]
        if src not in flat:
            return ""
        i = flat.index(src)
        parts = []
        if i > 0:
            prev = flat[i - 1]
            parts.append(f'<a class="prev" href="{rel_href(src, prev[:-3] + ".html")}"><span>Previous</span>{esc(self.nav_label(prev))}</a>')
        else:
            parts.append("<span></span>")
        if i + 1 < len(flat):
            nxt = flat[i + 1]
            parts.append(f'<a class="next" href="{rel_href(src, nxt[:-3] + ".html")}"><span>Next</span>{esc(self.nav_label(nxt))}</a>')
        return "".join(parts)

    def not_found(self):
        return f"""<!doctype html>
    <html lang="en"><head><meta charset="utf-8"><title>Not found - midad docs</title>
    <meta name="robots" content="noindex">
    <link rel="stylesheet" href="{SITE_URL}/docs/assets/docs.css"></head>
    <body><div class="shell"><main id="main"><article><h1>Not found</h1>
    <p>That page is not here. Start from the <a href="{SITE_URL}/docs/">documentation index</a>.</p>
    </article></main></div></body></html>
    """


def search_entry(page, section):
    return {
        "u": "" if page.src == "index.md" else rel_href("index.md", page.src[:-3] + ".html"),
        "t": page.title,
        "s": section,
        "d": page.description,
        "k": shard_of(page.src, section),
        "x": re.sub(r"\s+([,.;:!?])", r"\1", re.sub(r"\s+", " ", strip_tags(page.body_html))).strip(),
    }



SHARD_KEYS = {"Start": "start", "Learn": "learn", "Handbook": "handbook",
              "Reference": "reference", "CLI": "cli", "Releases": "releases",
              "Status": "status", "Blog": "blog"}


def shard_of(src, section):
    if src.startswith("reference/diagnostics/"):
        return "diagnostics"
    return SHARD_KEYS.get(section, "reference")


def write_search(out, entries):
    """A small manifest for the first keystroke, and one shard per section."""
    shard_dir = out / "search"
    shard_dir.mkdir(parents=True, exist_ok=True)
    manifest = [{k: e[k] for k in ("u", "t", "s", "d", "k")} for e in entries]
    (out / "search-index.json").write_text(
        json.dumps(manifest, ensure_ascii=False, separators=(",", ":")) + "\n")
    shards = {}
    for e in entries:
        shards.setdefault(e["k"], []).append(
            {"u": e["u"], "t": e["t"], "s": e["s"], "x": e["x"]})
    for name, rows in shards.items():
        (shard_dir / f"{name}.json").write_text(
            json.dumps(rows, ensure_ascii=False, separators=(",", ":")) + "\n")

def wait_for_port(host, port, seconds):
    deadline = time.time() + seconds
    while time.time() < deadline:
        try:
            with socket.create_connection((host, port), timeout=0.5):
                return True
        except OSError:
            time.sleep(0.1)
    return False


def normalize(text):
    lines = [ln.rstrip() for ln in text.strip("\n").splitlines()]
    while lines and not lines[-1]:
        lines.pop()
    return "\n".join(lines)


def strip_tags(html):
    text = re.sub(r"<script.*?</script>", " ", html, flags=re.S)
    text = re.sub(r"<[^>]+>", " ", text)
    return re.sub(r"\s+", " ", htmlmod.unescape(text)).strip()


def split_frontmatter(text):
    if not text.startswith("---\n"):
        return {}, text
    end = text.find("\n---\n", 4)
    if end == -1:
        return {}, text
    fm = {}
    for line in text[4:end].splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            fm[k.strip()] = v.strip().strip('"')
    return fm, text[end + 5:]


def build_toc(tokens):
    items = []

    def walk(nodes):
        for node in nodes:
            if node["level"] > 3:
                continue
            items.append(f'<li class="l{node["level"]}"><a href="#{node["id"]}">{esc(node["name"])}</a></li>')
            walk(node["children"])

    walk(tokens)
    if not items:
        return ""
    return ('<details class="toc" id="toc" open><summary>On this page</summary>'
            '<ul>' + "".join(items) + "</ul></details>")


# Headings that already carry an id are kept as they are. The generated pages
# write their own ids (page_builtins, page_types, page_diagnostics), so a regex
# that only matched bare <h2> gave those pages an empty table of contents: the
# component renders nothing when it has no entries, and with no JavaScript there
# was nothing to render later either.
HEADING = re.compile(r"<h([23])(?:\s+id=\"([^\"]+)\")?\s*>(.*?)</h\1>", re.S)


def toc_from_generated_html(body):
    """Headings of a page whose HTML the build did not write as Markdown.

    limits, the reference pages, the cli pages and the release pages come from
    midad spec, midad explain and CHANGELOG, so they have no Markdown tokens to
    read a table of contents from, and their headings carry no ids. This gives
    each heading an id and builds the same toc block the Markdown pages get, so
    a long reference page can be navigated the way the rest of the docs can.
    Returns (headings, toc_html, body). The third value is the body with the ids
    written into its heading tags, and it is the value the caller must keep:
    building the toc from one copy of the HTML and shipping another gave every
    generated page a contents list pointing at ids no element carried.
    """
    seen = {}
    headings = []
    items = []

    def replace(m):
        level, existing, inner = int(m.group(1)), m.group(2), m.group(3)
        text = htmlmod.unescape(re.sub(r"<[^>]+>", "", inner)).strip()
        if not text:
            return m.group(0)
        if existing:
            slug = existing
            seen[slug] = seen.get(slug, 0) + 1
        else:
            slug = slugify(text)
            if slug in seen:
                seen[slug] += 1
                slug = "%s-%d" % (slug, seen[slug])
            else:
                seen[slug] = 1
        headings.append((level, text, slug))
        items.append('<li class="l%d"><a href="#%s">%s</a></li>' % (level, slug, inner))
        if existing:
            return m.group(0)
        return '<h%d id="%s">%s</h%d>' % (level, slug, inner, level)

    body = HEADING.sub(replace, body)
    if not items:
        return [], "", body
    toc = ('<details class="toc" id="toc" open><summary>On this page</summary>'
           '<ul>' + "".join(items) + "</ul></details>")
    return headings, toc, body


LINK = re.compile(r'href="([^"]+)"')


def rewrite_links(html):
    def fix(m):
        href = m.group(1)
        if href.startswith(("http://", "https://", "#", "mailto:", "/")):
            return m.group(0)
        if href.endswith(".md"):
            href = href[:-3] + ".html"
        return f'href="{href}"'

    return LINK.sub(fix, html)


# ---------------------------------------------------------------------------
# generated pages
# ---------------------------------------------------------------------------


def generated_banner(tool, note=""):
    extra = f" {note}" if note else ""
    return (f'<div class="banner"><span class="badge">generated</span> '
            f'This page is written by <code>{esc(tool)}</code> at build time; it is not edited by hand.{esc(extra)}</div>')


def page_types(spec):
    rows = "".join(f"<li><code>{esc(t)}</code></li>" for t in spec["types"])
    return f"""{generated_banner("midad spec --json")}
<p>These are the type names a midad annotation accepts. The list is filtered
through the parser, so it cannot name a type the language does not have.</p>
<ul class="typelist">{rows}</ul>
<p>What each one means in practice is in <a href="../handbook/types.md">Types and values</a>.</p>
"""


def page_builtins(spec):
    notes = load_builtin_notes()
    support = load_builtin_support()
    groups = {}
    for b in spec["builtins"]:
        name = b["name"]
        prefix = name.split(".", 1)[0] + "." if "." in name else "core"
        groups.setdefault(prefix, []).append(b)
    order = ["core", "int.", "float.", "json.", "time.", "fs.", "env.", "crypto.",
             "hex.", "random.", "db."]
    order += [g for g in groups if g not in order]

    out = [generated_banner("midad spec --json"),
           f'<p>{len(spec["builtins"])} builtins, each with every parameter set it accepts and '
           'the type it returns. A <code>|</code> separates the types one argument may take. '
           f'The measured support table in <a href="../limits.md">Limits</a> covers '
           f'{len(support)} of them and states the counts; a builtin it does not list is '
           'marked not measured here rather than assumed.</p>',
           '<div class="builtin-index">']
    for g in order:
        if g not in groups:
            continue
        label = "core" if g == "core" else g.rstrip(".")
        links = "".join(f'<a href="#{esc(b["name"])}"><code>{esc(b["name"])}</code></a>' for b in groups[g])
        out.append(f'<div class="group"><div class="group-title">{esc(label)}</div><div class="chips">{links}</div></div>')
    out.append("</div>")

    for g in order:
        if g not in groups:
            continue
        label = "core" if g == "core" else g.rstrip(".") + " builtins"
        out.append(f'<h2 id="g-{esc(g.rstrip("."))}">{esc(label)}</h2>')
        for b in groups[g]:
            params = ", ".join("|".join(p) for p in b["params"])
            sig = f'{b["name"]}({params}) -&gt; {b["returns"]}'
            note = notes.get(b["name"], "")
            note_html = f"<p>{markdown_inline(note)}</p>" if note else ""
            mut_html = ""
            if b.get("mutates"):
                if b["returns"] == "void":
                    mut_html = ('<p class="mutates">Changes its first argument in place and '
                                'answers nothing, so the call is a statement on its own; using '
                                'its result is <code>E0260</code>.</p>')
                else:
                    mut_html = ('<p class="mutates">Changes its first argument in place, and '
                                'answers the element it removed.</p>')
            sets = "".join(
                f'<li><code>{esc(b["name"])}({esc(", ".join(p))}) -&gt; {esc(b["returns"])}</code></li>'
                for p in b["params"]) if len(b["params"]) > 1 else ""
            sets_html = f'<ul class="sets">{sets}</ul>' if sets else ""
            sup = support.get(b["name"])
            if sup:
                check = sup["check"].replace("`", "")
                if check == "none":
                    needs = "no grant"
                else:
                    m = re.match(r"^([A-Za-z_][A-Za-z0-9_.]*)(.*)$", check)
                    needs = (f'<code>{esc(m.group(1))}</code>{esc(m.group(2))}'
                             if m else esc(check))
                interp = sup["interpreter"]
                if interp.startswith("error:"):
                    interp_html = ('<span class="probe">probe error</span>'
                                   f'<span class="sr-only"> {esc(interp)}</span>')
                else:
                    interp_html = esc(interp)
                support_html = (
                    f'<p class="support">interpreter: {interp_html} &middot; '
                    f'Cranelift: {esc(sup["cranelift"])} &middot; C: {esc(sup["c"])} &middot; '
                    f'needs: {needs}</p>')
            else:
                support_html = ('<p class="support">backend support: not measured - this builtin is '
                                'not in the measured support table.</p>')
            out.append(f"""<div class="builtin" id="{esc(b["name"])}">
<div class="sig"><code>{sig}</code></div>{mut_html}{note_html}{sets_html}{support_html}
</div>""")
    return "\n".join(out)


def page_operators(spec):
    rows = []
    for op in spec["operators"]:
        rows.append(f'<tr><td><code>{esc(op["op"])}</code></td><td><code>{esc(op["result"])}</code></td>'
                    f'<td>{markdown_inline(op["note"])}</td></tr>')
    return f"""{generated_banner("midad spec --json")}
<p>The operators where midad differs from the language you are coming from.
The rest of the expression grammar is in <a href="../handbook/control-flow.md">Control flow</a>.</p>
<table class="table"><thead><tr><th>operator</th><th>result</th><th>note</th></tr></thead>
<tbody>{''.join(rows)}</tbody></table>
"""


def page_layout(spec):
    lay = spec["layout"]
    rules = "".join(f"<li>{markdown_inline(r)}</li>" for r in lay["rules"])
    return f"""{generated_banner("midad spec --json")}
<p>The layout the tool enforces. <code>midad new</code> writes it, and <code>midad check</code> refuses a project that breaks a rule.</p>
<table class="table"><thead><tr><th>path</th><th>what it holds</th></tr></thead><tbody>
<tr><td>manifest</td><td><code>{esc(lay["manifest"])}</code></td></tr>
<tr><td>entry</td><td><code>{esc(lay["entry"])}</code></td></tr>
<tr><td>code</td><td><code>{esc(lay["code"])}</code></td></tr>
<tr><td>handlers</td><td><code>{esc(lay["handlers"])}</code></td></tr>
<tr><td>third party</td><td><code>{esc(lay["third_party"])}</code></td></tr>
</tbody></table>
<h2 id="rules">Rules</h2><ul>{rules}</ul>
<p><a href="../handbook/layout.md">Project layout</a> explains what each rule is for.</p>
"""


FAMILY = [
    ("E00", "Frontmatter and files"),
    ("E01", "Syntax"),
    ("E02", "Names, types and statements"),
    ("E03", "Permissions, imports and projects"),
    ("E04", "Layout"),
    ("W0", "Warnings"),
    ("R0", "Runtime errors"),
]


def family_of(code):
    for prefix, label in FAMILY:
        if code.startswith(prefix):
            return label
    return "Other"


def page_diagnostics(codes):
    rows = codes["codes"]
    counts = {}
    for row in rows:
        counts[family_of(row["code"])] = counts.get(family_of(row["code"]), 0) + 1
    out = [generated_banner("midad explain --json"),
           f'<p>{len(rows)} codes. Every refusal midad makes carries one; the table below is the same '
           'table the binary reads, so <code>midad explain CODE</code> and this page cannot disagree.</p>']
    for prefix, label in FAMILY:
        fam = [r for r in rows if family_of(r["code"]) == label]
        if not fam:
            continue
        out.append(f'<h2 id="f-{esc(prefix)}">{esc(label)} <span class="count">{len(fam)}</span></h2>')
        out.append('<table class="table codes"><thead><tr><th>code</th><th>severity</th><th>message</th></tr></thead><tbody>')
        for r in fam:
            out.append(f'<tr><td><a href="diagnostics/{esc(r["code"])}.html"><code>{esc(r["code"])}</code></a></td>'
                       f'<td><span class="sev {esc(r["severity"])}">{esc(r["severity"])}</span></td>'
                       f'<td>{markdown_inline(r["message"])}</td></tr>')
        out.append("</tbody></table>")
    return "\n".join(out)


def page_one_code(row, codes):
    code = row["code"]
    message = row["message"] if row["message"].strip() not in ("", "-") else ""
    fix = row["fix"] if row["fix"].strip() not in ("", "-") else ""
    same = [r for r in codes["codes"] if family_of(r["code"]) == family_of(code) and r["code"] != code]
    siblings = "".join(f'<a href="{esc(r["code"])}.html"><code>{esc(r["code"])}</code></a>' for r in same[:40])
    if message and fix:
        head = (f'<p class="codemessage">{markdown_inline(message)}</p>'
                f'<h2 id="fix">What to do</h2>\n<p>{markdown_inline(fix)}</p>')
    else:
        # a code raised with a message built at the call site has no template in
        # the table; say so rather than printing a dash as if it were content
        head = ('<p class="codemessage">This code is raised with a message built where the '
                'checker raises it, so the binary has no message template and no fix text for '
                f'it: <code>midad explain {esc(code)}</code> prints a dash in both places. '
                'The message in a real diagnostic names what the checker saw.</p>')
    return f"""{generated_banner("midad explain " + code)}
<div class="codehead"><span class="badge big">{esc(code)}</span>
<span class="sev {esc(row["severity"])}">{esc(row["severity"])}</span></div>
{head}
<h2 id="explain">From the binary</h2>
<pre class="console"><code class="language-console">$ midad explain {esc(code)}
{esc(code)} ({esc(row["severity"])})
  {esc(row["message"])}
  fix: {esc(row["fix"])}</code></pre>
<p>A message template can carry <code>{{}}</code> where the checker fills in the values it saw:
the type it expected, the target it refused, the name it could not find.</p>
<h2 id="related">Other codes in this family</h2>
<p class="chips">{siblings}</p>
<p><a href="../diagnostics.html">All diagnostic codes</a></p>
"""


def page_cli(usage):
    text = usage.strip()
    return f"""{generated_banner("midad", "It is the usage text of the binary you installed.")}
<pre class="console"><code class="language-console">$ midad
{esc(text)}</code></pre>
<p>One page per subcommand: <a href="check.html">check</a>, <a href="run.html">run</a>,
<a href="build.html">build</a>, <a href="fmt.html">fmt</a>, <a href="new.html">new</a>,
<a href="vendor.html">vendor</a>, <a href="ast.html">ast</a>,
<a href="explain.html">explain</a>, <a href="spec.html">spec</a>.</p>
<p>Exit codes: <code>0</code> when there are no errors, <code>1</code> when there is at least
one, and <code>2</code> when the command itself was wrong (a path that does not exist,
an unknown flag).</p>
"""


def page_builtin_support(spec=None):
    """The measured builtin support table, read out of docs/BUILTIN-SUPPORT.md.

    This is the only place the site states the counts. The file is the measured
    record - one probe program per builtin, run interpreted, built with
    --native-all, and built with --native-all --backend cranelift - and a test in
    the repository recounts it, so the page quotes it instead of restating it.
    """
    path = ROOT / "docs" / "BUILTIN-SUPPORT.md"
    if not path.exists():
        return ""
    text = path.read_text()
    counts = []
    for m in re.finditer(r"^\| ([a-zA-Z][^|]*) \| (\d+) \|$", text, re.M):
        counts.append((m.group(1).strip(), m.group(2).strip()))
    rows = []
    for line in text.splitlines():
        m = re.match(r"^\| `([^`]+)` \| ([^|]+) \| ([^|]+) \| ([^|]+) \| ([^|]+) \|$", line.strip())
        if m:
            cells = [m.group(i).strip().replace("`", "") for i in (2, 3, 4, 5)]
            rows.append((m.group(1), cells))
    if not rows:
        return ""
    count_html = "".join(f'<tr><td>{esc(k)}</td><td class="num">{esc(v)}</td></tr>' for k, v in counts)

    # The file's own "How to read a cell" list is the wording, not a paraphrase of
    # it: the bullet for a probe error changed once already and the page kept the
    # old sentence, which is how it came to contradict its own count row.
    howto = []
    lines = text.splitlines()
    for i, line in enumerate(lines):
        if line.strip().lower().startswith("how to read a cell"):
            for nxt in lines[i + 1:]:
                if nxt.startswith("- "):
                    howto.append(nxt[2:].strip())
                elif howto and nxt.startswith("  ") and nxt.strip():
                    howto[-1] += " " + nxt.strip()
                elif not nxt.strip():
                    continue
                else:
                    break
            break
    howto_html = ""
    if howto:
        howto_html = ('<p>How to read a cell:</p><ul class="cells">'
                      + "".join(f"<li>{markdown_inline(b)}</li>" for b in howto) + "</ul>")

    # Two facts the page states about this table, both read out of it rather than
    # written down: which cells are not answers, and which printed builtins have
    # no row. Both sentences go stale on their own otherwise.
    probe_names = [name for name, cells in rows
                   if cells[0].startswith("error:") or "probe" in cells[0]]
    if probe_names:
        listed = ", ".join(f"<code>{esc(n)}</code>" for n in probe_names)
        probe_tail = (f"Cells that are not support answers: {listed}. Each keeps the compiler's "
                      "message for a screen reader.")
    else:
        probe_tail = "No cell in this table is a probe error: every row is an answer."

    spec_names = [b["name"] for b in (spec or {}).get("builtins", [])]
    table_names = {name for name, _cells in rows}
    absent = [n for n in spec_names if n not in table_names]
    if absent:
        listed = ", ".join(f"<code>{esc(n)}</code>" for n in absent)
        missing_tail = (f"In <code>midad spec</code> and not in this table: {listed}. Their "
                        "backend support is unknown here rather than assumed, and the two counts "
                        "are reported as they are.")
    elif spec_names:
        missing_tail = ("Every builtin <code>midad spec</code> prints has a row in this table, so "
                        "there is nothing here the site can only guess at.")
    else:
        missing_tail = ""
    def cell(c):
        # A cell that carries a compiler message is a failed probe, not a support
        # answer: the message is kept for a screen reader and the cell says what it
        # is, so a probe error can never read as a verdict on a backend.
        if c.startswith("error:"):
            return f'<td><span class="probe">probe error</span><span class="sr-only"> {esc(c)}</span></td>'
        return f"<td>{esc(c)}</td>"

    row_html = "".join(
        f'<tr><td><a href="reference/builtins.html#{esc(name)}"><code>{esc(name)}</code></a></td>'
        + "".join(cell(c) for c in cells) + "</tr>"
        for name, cells in rows)
    return f"""<h2 id="builtin-support">Which builtins each backend supports</h2>
<p>Measured, not read off the source. For every builtin the interpreter dispatches, one
minimal program was written, run interpreted, built with <code>--native-all</code> (the C
backend, with its documented fallback to Cranelift) and built with
<code>--native-all --backend cranelift</code>, then run. <code>docs/BUILTIN-SUPPORT.md</code>
is that record, and a test in the repository recounts this table and fails if it disagrees
with the measurements.</p>
<table class="table"><thead><tr><th>measured</th><th>count</th></tr></thead><tbody>{count_html}</tbody></table>
{howto_html}
<table class="table"><thead><tr><th>builtin</th><th>interpreter</th><th>Cranelift</th><th>C</th><th>check</th></tr></thead>
<tbody>{row_html}</tbody></table>
<p>{probe_tail}</p>
<p>{missing_tail}</p>
<h2 id="imports-outside-the-root">Imports outside the project root</h2>
<p>An import outside the project root is a warning, not a refusal, and the imported code runs
under the importing program's grants.</p>
"""


def page_limits(path, codes, spec=None):
    text = path.read_text()
    text = re.sub(r"^# .*\n", "", text, count=1)
    text = re.sub(r"\]\((\.\./)?([A-Za-z0-9_./-]+)\.md(#[^)]*)?\)",
                  lambda m: f"]({REPO}/blob/main/{m.group(2)}.md{m.group(3) or ''})", text)
    text = re.sub(r"\]\(([A-Za-z0-9_./-]+)\.md\)", lambda m: f"]({REPO}/blob/main/docs/{m.group(1)}.md)", text)
    md = markdown.Markdown(extensions=["extra", "sane_lists"])
    body = md.convert(text)
    return f"""<div class="banner"><span class="badge">from the repository</span>
This page is <code>docs/LIMITS.md</code> rendered as it is at build time. Nothing is
softened, reordered or left out.</div>
{body}
{page_builtin_support(spec)}
"""


def page_security(path):
    """docs/SECURITY.md, rendered as it is, the way limits is."""
    return page_repo_doc(path, "docs/SECURITY.md")


def page_repo_doc(path, name):
    """A repository document, rendered as it is.

    The file is the record, so the page must not soften or reorder it. Links that
    point at repository files become links to those files on GitHub; a link to a
    directory in the repository becomes a tree link.
    """
    text = path.read_text()
    text = re.sub(r"^# .*\n", "", text, count=1)
    text = re.sub(r"\]\((\.\./)?([A-Za-z0-9_./-]+)/\)",
                  lambda m: f"]({REPO}/tree/main/{m.group(2)}/)", text)
    text = re.sub(r"\]\((\.\./)?([A-Za-z0-9_./-]+)\.md(#[^)]*)?\)",
                  lambda m: f"]({REPO}/blob/main/{m.group(2)}.md{m.group(3) or ''})", text)
    text = re.sub(r"\]\(([A-Za-z0-9_./-]+)\.md\)", lambda m: f"]({REPO}/blob/main/docs/{m.group(1)}.md)", text)
    md = markdown.Markdown(extensions=["extra", "sane_lists"])
    body = md.convert(text)
    return f"""<div class="banner"><span class="badge">from the repository</span>
This page is <code>{name}</code> rendered as it is at build time. Nothing is
softened, reordered or left out.</div>
{body}
"""


# ---------------------------------------------------------------------------
# releases: one page per CHANGELOG.md entry, written by the build
# ---------------------------------------------------------------------------


def updates_of(count=3):
    """The last few releases, as the landing page's closing note.

    Same input as the release pages: CHANGELOG.md. A version appears here
    because its entry is in the changelog, with the date and the first thing
    that entry says. Nothing is written twice.
    """
    items = []
    for release in CHANGELOG_RELEASES[:count]:
        slug = release_slug(release["version"])
        items.append({
            "version": release["version"],
            "date": release["date"],
            "line": re.sub(r"[`*]", "", release["summary"] or ""),
            "href": f"/releases/{slug}/",
        })
    return items


def updates_html(items):
    """The section, in the same shape the app renders: heading, rows, one link.

    A row carries the summary the changelog wrote for that release, and only
    the version and the date when it wrote none. Nothing is cut to fit.
    """
    rows = []
    for item in items:
        line = (f'<span class="line">{esc(item["line"])}</span>'
                if item["line"] else "")
        rows.append(
            f'      <li><a href="{item["href"]}">'
            f'<span class="relver">{item["version"]}</span>'
            f'<span class="reldate">{item["date"]}</span>{line}</a></li>')
    return (
        '<!-- updates:begin: written by build.py from CHANGELOG.md, do not edit -->\n'
        '<section id="updates" class="updates">\n'
        '  <h2><span class="en">updates</span><span class="ar" lang="ar">آخر التحديثات</span></h2>\n'
        '  <ul class="rel">\n'
        + "\n".join(rows) + '\n'
        '  </ul>\n'
        '  <p class="note"><a href="/releases/"><span class="en">Every release, with the changelog entry it came from</span>'
        '<span class="ar" lang="ar">كل الإصدارات، مع مدخل السجل الذي جاءت منه</span></a></p>\n'
        '</section>\n'
        '<!-- updates:end -->'
    )


def write_landing_updates():
    """Put the closing note into the hand-written landing page, between markers.

    The page is hand-written, but this block is not: it is the changelog, and
    the build owns it. site/index.html is the export of this file, so the app
    and the export show the same three releases.
    """
    path = SITE_ROOT / "landing.html"
    source = path.read_text()
    block = updates_html(updates_of())
    pattern = re.compile(r"<!-- updates:begin.*?<!-- updates:end -->", re.S)
    if not pattern.search(source):
        sys.exit("landing.html has no updates markers for build.py to fill")
    path.write_text(pattern.sub(lambda _: block, source))


def first_line_of(body, limit=150):
    """The first thing an entry says, for the index. Not a summary of our own."""
    for line in body.splitlines():
        line = line.strip()
        if not line or line.startswith(("#", "|", ">", "```")):
            continue
        line = re.sub(r"^[-*+]\s+", "", line)
        line = re.sub(r"\[([^\]]+)\]\([^)]*\)", r"\1", line)
        line = re.sub(r"[`*]", "", line)
        line = re.sub(r"\s+", " ", line).strip()
        if not line:
            continue
        if len(line) > limit:
            line = line[:limit].rsplit(" ", 1)[0] + "..."
        return line
    return ""


RELEASE_WORKFLOW = ROOT / ".github" / "workflows" / "release.yml"

# Which archives a release attaches is decided by the matrix in
# .github/workflows/release.yml, so that file is the only list that cannot drift
# from the release: a target commented out there is not offered on a page, and a
# target added there appears without anyone editing prose. This table only says
# what a reader needs for a target the matrix builds; a target with no line here
# stops the build instead of shipping undescribed.
ARCHIVE_NEEDS = {
    "x86_64-unknown-linux-gnu": "glibc 2.34 or newer (Ubuntu 22.04+, Debian 12+)",
    "aarch64-unknown-linux-gnu": "glibc 2.39 or newer (Ubuntu 24.04+)",
    "x86_64-apple-darwin": "macOS on Intel",
    "aarch64-apple-darwin": "macOS on Apple silicon",
}

# What the project means to ship, from docs/RELEASING.md. A target named here
# that the matrix does not build is stated on the page as missing, which is how
# the Apple silicon gap reaches a reader as a sentence and not as a silence.
INTENDED_TARGETS = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
]

FAMILY_ARCH = [
    ("unknown-linux-gnu", "Linux", {"x86_64": "x86-64", "aarch64": "arm64"}),
    ("apple-darwin", "macOS", {"x86_64": "Intel", "aarch64": "Apple silicon"}),
]

COUNT_WORDS = {1: "one", 2: "two", 3: "three", 4: "four", 5: "five", 6: "six"}


def release_archives():
    """The target triples the release workflow builds, in the order it builds them."""
    if not RELEASE_WORKFLOW.is_file():
        sys.exit(f"no release workflow at {RELEASE_WORKFLOW}")
    targets = []
    for line in RELEASE_WORKFLOW.read_text().splitlines():
        # a commented-out entry is a target this release does not build
        if line.lstrip().startswith("#"):
            continue
        found = re.match(r"\s*target:\s*([A-Za-z0-9_.\-]+)\s*$", line)
        if found:
            targets.append(found.group(1))
    if not targets:
        sys.exit("release.yml: no matrix targets, so the archive list cannot be derived")
    for target in targets:
        if target not in ARCHIVE_NEEDS:
            sys.exit(f"release.yml builds {target} and ARCHIVE_NEEDS has no line for it: "
                     "say what a reader needs for that target")
    return targets


def archive_gap_targets(targets):
    """The targets the project means to ship that this release does not carry."""
    return [t for t in INTENDED_TARGETS if t not in targets]


def archive_gap(targets):
    """Those same missing targets, as the words a reader needs."""
    return [ARCHIVE_NEEDS[t] for t in archive_gap_targets(targets)]


def archive_platform_ar(target):
    """A target as the Arabic line names it: macOS (Apple silicon)."""
    for suffix, name, arches in FAMILY_ARCH:
        if target.endswith(suffix) and target.split("-")[0] in arches:
            return f"{name} ({arches[target.split('-')[0]]})"
    return target


def archive_families(targets, sep=", ", join=" and "):
    """'Linux (x86-64, arm64) and macOS (Intel)', from the targets that exist."""
    groups = []
    for suffix, name, arches in FAMILY_ARCH:
        present = [arches[t.split("-")[0]] for t in targets
                   if t.endswith(suffix) and t.split("-")[0] in arches]
        if present:
            groups.append(f"{name} ({sep.join(present)})")
    return join.join(groups)


def archives_markdown(targets):
    """The archive table a page prints, and the gap under it when there is one."""
    count = COUNT_WORDS.get(len(targets), str(len(targets)))
    rows = "\n".join(f"| `midad-{t}.tar.gz` | {ARCHIVE_NEEDS[t]} |" for t in targets)
    text = (f"This release attaches {count} archives, each with a `.sha256` next to it:\n\n"
            "| archive | needs |\n| --- | --- |\n" + rows)
    gap = archive_gap(targets)
    if gap:
        verb = "has" if len(gap) == 1 else "have"
        text += f"\n\n{', '.join(gap)} {verb} no archive in this release. Build from a checkout, below."
    return text


def fill_archives(body):
    """Put the release's own archive list into the pages that print one."""
    targets = release_archives()
    gap = archive_gap(targets)
    body = body.replace("{{archives}}", archives_markdown(targets))
    body = body.replace("{{platforms}}", archive_families(targets))
    body = body.replace("{{platforms_gap}}",
                        f" {', '.join(gap)} has no archive in this release." if gap else "")
    return body


def landing_archives_html(targets):
    """The landing page's archive line, in both languages, from the same list."""
    href = f"{REPO}/releases/tag/v{VERSION}"
    en = (f"Archives for {archive_families(targets)} on the "
          f"<a href=\"{href}\">v{VERSION} release</a>, each with a <code>.sha256</code>.")
    ar = (f"أرشيفات {archive_families(targets, sep=' و', join=' و')} على "
          f"<a href=\"{href}\">إصدار v{VERSION}</a>، ومع كل أرشيف <code dir=\"ltr\">.sha256</code>.")
    gap = archive_gap(targets)
    if gap:
        en += f" {', '.join(gap)} has no archive in this release."
        ar += (" لا يوجد أرشيف لـ" + " و".join(archive_platform_ar(t)
                                                 for t in archive_gap_targets(targets))
               + " في هذا الإصدار.")
    return ('<!-- archives:begin: written by build.py from .github/workflows/release.yml, '
            'do not edit -->\n'
            f'      <li class="prose"><span class="en">{en}</span>'
            f'<span class="ar" lang="ar">{ar}</span></li>\n'
            '      <!-- archives:end -->')


def write_landing_archives():
    """Fill the landing page's archive line, between markers, the way updates are."""
    path = SITE_ROOT / "landing.html"
    source = path.read_text()
    pattern = re.compile(r"<!-- archives:begin.*?<!-- archives:end -->", re.S)
    if not pattern.search(source):
        sys.exit("landing.html has no archives markers for build.py to fill")
    block = landing_archives_html(release_archives())
    path.write_text(pattern.sub(lambda _: block, source))


def release_macos_note(version):
    """What a release page can say about macOS without guessing."""
    if version != VERSION:
        return ("The macOS archives, where a release has them, sit next to the Linux one on "
                "that release's page.")
    targets = release_archives()
    macos = [f"<code>midad-{t}.tar.gz</code>" for t in targets if t.endswith("apple-darwin")]
    if not macos:
        return "This release attaches no macOS archive; the Linux archives are the only ones in it."
    note = "This release also attaches " + " and ".join(macos) + "."
    gap = archive_gap(targets)
    if gap:
        note += f" There is no {', '.join(gap)} archive in it."
    return note


def release_install_html(version):
    """The install command for one version, taken from the install page.

    The archive names and the steps are the ones getting-started/install.md
    prints, with this release's tag in the URL. Nothing here is a new way to
    install midad.
    """
    archive = "midad-x86_64-unknown-linux-gnu.tar.gz"
    base = f"{REPO}/releases/download/v{version}"
    return code_block("\n".join([
        f"$ curl -LO {base}/{archive}",
        f"$ curl -LO {base}/{archive}.sha256",
        f"$ sha256sum -c {archive}.sha256",
        f"$ tar xzf {archive}",
        "$ install -m 0755 midad ~/.local/bin/midad",
    ]), "console")


def page_release(release):
    version, date, body = release["version"], release["date"], release["body"]
    md = markdown.Markdown(extensions=["extra", "sane_lists"])
    changed = md.convert(body)
    # a fenced block in the entry gets the same frame as every other block here
    changed = re.sub(r'<pre><code(?: class="language-([^"]+)")?>(.*?)</code></pre>',
                     lambda m: code_block(htmlmod.unescape(m.group(2)), m.group(1) or ""),
                     changed, flags=re.S)
    standing = ("the version this site documents" if version == VERSION
                else "an earlier release")
    return f"""<div class="banner"><span class="badge">from the changelog</span>
This page is the <code>CHANGELOG.md</code> entry for midad {version}, released {date}, rendered as
it is at build time. It is {standing}.</div>
<h2>Install {version}</h2>
<p>Download the archive for your machine from this release, check it, and put the binary on
your path:</p>
{release_install_html(version)}
<p>{release_macos_note(version)} With cargo, <code>cargo install midad
--locked</code> builds the latest published crate; add <code>--version {version}</code> to pin this
one. <a href="../getting-started/install.html">Every install path</a> is on the install page.</p>
<h2>What changed</h2>
{changed}
"""


def page_blog_index(posts):
    """The /blog/ index, built from the articles' own frontmatter.

    A post that exists is listed and a post that does not cannot be: the same
    read of website/content/blog/ produces the page, its sitemap entry and its
    llms.txt line, so there is nothing to keep in step by hand.
    """
    items = []
    for post in posts:
        tags = "".join(f'<span class="tag">{esc(tag)}</span>' for tag in post["tags"])
        items.append(f"""<section class="post">
<h2><a href="{post['slug']}.html">{esc(post['title'])}</a></h2>
<p class="post-meta"><time datetime="{post['date']}">{post['date']}</time>{tags}</p>
<p>{esc(post['description'])}</p>
<p><a href="{post['slug']}.html">Read the article</a></p>
</section>""")
    return f"""<p>How midad is built, one article per decision that was hard. Each one is
published here first, and the code in it was run against the version this site
documents; a copy may appear elsewhere with this page as its canonical URL.</p>
<p>For what the language is rather than how it was made, start at the
<a href="../index.html">documentation</a>. For what it does not do yet, there is
<a href="../limits.html">one page</a>.</p>
{chr(10).join(items)}
"""


def page_releases(releases):
    rows = []
    for release in releases:
        version = release["version"]
        now = " (current)" if version == VERSION else ""
        rows.append(
            f'<tr><td><a href="{release_slug(version)}.html">{version}</a>{now}</td>'
            f'<td>{release["date"]}</td><td>{esc(first_line_of(release["body"]))}</td></tr>')
    return f"""<p>Every release of midad, newest first. Each page is the <code>CHANGELOG.md</code> entry
for that version, rendered as the build reads it, with the install command for it. An entry
written in the changelog becomes a page here on the next build; there is nothing else to do.</p>
<table>
<thead><tr><th>version</th><th>released</th><th>the first thing the entry says</th></tr></thead>
<tbody>
{chr(10).join(rows)}
</tbody>
</table>
<p>This site documents version {VERSION}. <a href="../limits.html">What does not work yet</a> is
the honest list of what is still missing.</p>
"""


# ---------------------------------------------------------------------------
# builtin notes: short, hand-written one-liners keyed by builtin name
# ---------------------------------------------------------------------------


def load_builtin_support():
    """Backend support per builtin, from docs/BUILTIN-SUPPORT.md at HEAD.

    The table is the measured record: one probe program per builtin, run
    interpreted, built with --native-all, and built with --native-all --backend
    cranelift. Nothing here is inferred; a builtin the table does not list is
    reported as not measured.
    """
    path = ROOT / "docs" / "BUILTIN-SUPPORT.md"
    if not path.exists():
        return {}
    rows = {}
    for line in path.read_text().splitlines():
        m = re.match(r"^\| `([^`]+)` \| ([^|]+) \| ([^|]+) \| ([^|]+) \| ([^|]+) \|$", line.strip())
        if m:
            rows[m.group(1)] = {
                "interpreter": m.group(2).strip(),
                "cranelift": m.group(3).strip(),
                "c": m.group(4).strip(),
                "check": m.group(5).strip(),
            }
    return rows


def load_builtin_notes():
    path = ROOT / "website" / "notes" / "builtins.md"
    if not path.exists():
        return {}
    notes = {}
    for line in path.read_text().splitlines():
        m = re.match(r"^- `([^`]+)` (.*)$", line.strip())
        if m:
            notes[m.group(1)] = m.group(2)
    return notes


def markdown_inline(text):
    if not text:
        return ""
    return markdown.markdown(text, extensions=["extra"]).strip().removeprefix("<p>").removesuffix("</p>")


# ---------------------------------------------------------------------------
# the crawler layer: descriptions, breadcrumbs, structured data, llms.txt
# ---------------------------------------------------------------------------


# ---------------------------------------------------------------------------
# articles: the /blog section
# ---------------------------------------------------------------------------

BLOG_DIR = CONTENT / "blog"
_BLOG_POSTS = None


def is_blog(src):
    return src.startswith("blog/")


def blog_posts():
    """Every article in website/content/blog/, newest first.

    One file is the whole job. The file name is the slug and the frontmatter
    carries the title, the description, the date, the tags and the dev.to copy
    once it exists; the index, the sitemap entry, the canonical, the JSON-LD,
    the llms.txt line and the search row are all read out of that one file. An
    article is never described in two places, so the two can never disagree.
    """
    global _BLOG_POSTS
    if _BLOG_POSTS is not None:
        return _BLOG_POSTS
    posts = []
    for path in sorted(BLOG_DIR.glob("*.md")):
        fm, _body = split_frontmatter(path.read_text())
        title = fm.get("title", "").strip()
        if not title:
            sys.exit(f"{path}: an article needs a title in its frontmatter")
        date = fm.get("date", "").strip()
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
            sys.exit(f"{path}: an article needs date: YYYY-MM-DD in its frontmatter, got {date!r}")
        updated = fm.get("updated", "").strip() or date
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", updated):
            sys.exit(f"{path}: updated: must be YYYY-MM-DD when it is written, got {updated!r}")
        posts.append({
            "src": f"blog/{path.stem}.md",
            "slug": path.stem,
            "title": title,
            "description": fm.get("description", "").strip(),
            "date": date,
            "updated": updated,
            "tags": [t.strip() for t in fm.get("tags", "").split(",") if t.strip()],
            "devto": fm.get("devto", "").strip(),
        })
    posts.sort(key=lambda post: (post["date"], post["slug"]), reverse=True)
    _BLOG_POSTS = posts
    return posts


def blog_by_src():
    return {post["src"]: post for post in blog_posts()}


# ---------------------------------------------------------------------------
# changelog: the /changelog section
# ---------------------------------------------------------------------------

CHANGELOG_DIR = CONTENT / "changelog"
_CHANGELOG_ENTRIES = None


def is_changelog(src):
    return src.startswith("changelog/")


def changelog_entries():
    """Every entry in website/content/changelog/, newest first.

    One file is the whole entry: the file name is the slug, and the frontmatter
    carries the title, the date, the one-line description and the pull request
    that made the change. The list page, the entry's own page, its sitemap
    entry, its llms.txt line and its search row are all read out of that file,
    so an entry is never described in two places.

    A file missing any of those fields stops the build and names the file. An
    entry that is quietly skipped is a change the site claims did not happen.
    """
    global _CHANGELOG_ENTRIES
    if _CHANGELOG_ENTRIES is not None:
        return _CHANGELOG_ENTRIES
    if not CHANGELOG_DIR.exists():
        sys.exit(f"missing changelog directory: {CHANGELOG_DIR}")
    entries = []
    for path in sorted(CHANGELOG_DIR.glob("*.md")):
        fm, _body = split_frontmatter(path.read_text())
        for field in ("title", "description", "date", "pr"):
            if not fm.get(field, "").strip():
                sys.exit(f"{path}: a changelog entry needs {field}: in its frontmatter")
        date = fm["date"].strip()
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
            sys.exit(f"{path}: date: must be YYYY-MM-DD, got {date!r}")
        pr = fm["pr"].strip().lstrip("#")
        if not re.fullmatch(r"\d+", pr):
            sys.exit(f"{path}: pr: must be a pull request number like 115, got {pr!r}")
        entries.append({
            "src": f"changelog/{path.stem}.md",
            "slug": path.stem,
            "title": fm["title"].strip(),
            "description": fm["description"].strip(),
            "date": date,
            "pr": pr,
        })
    entries.sort(key=lambda entry: (entry["date"], entry["slug"]), reverse=True)
    _CHANGELOG_ENTRIES = entries
    return entries


def changelog_by_src():
    return {entry["src"]: entry for entry in changelog_entries()}


def page_changelog_index(entries):
    """The /changelog/ index: every entry, newest first, one line each."""
    items = []
    for entry in entries:
        items.append(f"""<section class="post">
<h2><a href="{entry['slug']}.html">{esc(entry['title'])}</a></h2>
<p class="post-meta"><time datetime="{entry['date']}">{entry['date']}</time></p>
<p>{esc(entry['description'])}</p>
<p><a href="{entry['slug']}.html">What changed</a></p>
</section>""")
    return f"""<p>What changed in midad, newest first. One entry per change a reader
can act on: what changed, why it matters, and what to do about it now. CI, documentation and
site-only changes are not listed; they live in the repository.</p>
<p>For the version-by-version record, with the breaking changes and what they cost, there is
<a href="../releases/index.html">one page per release</a>.</p>
{chr(10).join(items)}
"""


def page_url(src):
    if src == LAUNCH:
        return SITE_URL + "/launch/"
    if is_changelog(src):
        return SITE_URL + app_route_of(src)
    if is_blog(src):
        return SITE_URL + app_route_of(src)
    if src == "index.md":
        return DOCS_URL + "/"
    return f"{DOCS_URL}/{src[:-3]}.html"


def resolve_src(src, path):
    if path.startswith("/"):
        return path.lstrip("/")
    return posixpath.normpath(posixpath.join(posixpath.dirname(src), path))


def plain_inline(html):
    """Tag-free text that keeps inline code as `backticks`, for JSON-LD answers."""
    text = re.sub(r"<code>(.*?)</code>",
                  lambda m: "`" + strip_tags(m.group(1)) + "`", html, flags=re.S)
    return re.sub(r"\s+", " ", strip_tags(text)).strip()


def first_paragraph(body_html):
    for m in re.finditer(r"<p>(.*?)</p>", body_html, re.S):
        text = strip_tags(m.group(1))
        if text:
            return text
    return ""


def make_description(text, limit=158):
    text = re.sub(r"\s+", " ", text or "").strip()
    if len(text) <= limit:
        return text
    cut = text[:limit]
    if " " in cut:
        cut = cut[:cut.rfind(" ")]
    return cut.rstrip(" ,;:-")


def is_reference(src):
    return src.startswith(("reference/", "cli/"))


def code_description(code, row):
    message = (row.get("message") or "").strip()
    fix = (row.get("fix") or "").strip()
    severity = row.get("severity", "diagnostic")
    if message not in ("", "-"):
        text = f"{code} is a midad {severity} diagnostic: {message}"
        if fix not in ("", "-"):
            text += f" What to do: {fix}."
        else:
            text += "."
        return make_description(text)
    return make_description(f"{code} is a midad {severity} diagnostic, raised with a message "
                            f"built where the checker raises it; the binary has no message "
                            f"template for this one.")


def breadcrumb_html(trail, url):
    items = []
    for name, href in trail:
        if href:
            items.append(f'<li><a href="{esc_attr(href)}">{esc(name)}</a></li>')
        else:
            items.append(f'<li aria-current="page">{esc(name)}</li>')
    return ('<nav class="crumbs" aria-label="Breadcrumb"><ol>' + "".join(items)
            + "</ol></nav>")


def breadcrumb_list(trail, url):
    items = []
    for i, (name, href) in enumerate(trail, start=1):
        items.append({"@type": "ListItem", "position": i, "name": name,
                      "item": href or url})
    return {"@type": "BreadcrumbList", "itemListElement": items}


ORGANIZATION = {"@type": "Organization", "name": "midadlang", "url": REPO}
ORG_URL = "https://github.com/midadlang"
CRATES_URL = "https://crates.io/crates/midad"
# The other places this project is the same project. Nothing invented: the org
# page and the crates page are both live, and a crawler uses these to join them
# to the site instead of treating them as unrelated results.
SAME_AS = [ORG_URL, CRATES_URL]


def tech_article(page, url):
    return {
        "@type": "TechArticle",
        "@id": url + "#article",
        "headline": page.title,
        "description": page.description,
        "url": url,
        "mainEntityOfPage": {"@type": "WebPage", "@id": url},
        "inLanguage": "en",
        "dateModified": page.lastmod,
        "author": ORGANIZATION,
        "publisher": {**ORGANIZATION, "logo": {"@type": "ImageObject", "url": LOGO}},
        "isPartOf": {"@type": "WebSite", "@id": SITE_URL + "/#website",
                     "name": "midad docs", "url": SITE_URL + "/"},
        "about": {"@type": "SoftwareSourceCode", "name": "midad", "codeRepository": REPO,
                  "programmingLanguage": "midad", "softwareVersion": VERSION},
    }


def website_node():
    return {"@type": "WebSite", "@id": SITE_URL + "/#website", "name": "midad",
            "url": SITE_URL + "/", "description": ONE_LINE,
            "inLanguage": "en", "publisher": ORGANIZATION}


def software_source_code():
    return {
        "@type": "SoftwareSourceCode",
        "@id": REPO + "#source",
        "name": "midad",
        "description": ONE_LINE,
        "codeRepository": REPO,
        "sameAs": SAME_AS,
        "programmingLanguage": "midad",
        "softwareVersion": VERSION,
        "license": "https://opensource.org/licenses/MIT",
        "author": ORGANIZATION,
        "dateModified": SITE_DATE,
        "url": SITE_URL + "/",
    }


def software_application():
    return {
        "@type": "SoftwareApplication",
        "@id": SITE_URL + "/#application",
        "name": "midad",
        "description": ONE_LINE,
        "applicationCategory": "DeveloperApplication",
        "operatingSystem": "Linux, macOS",
        "softwareVersion": VERSION,
        "license": "https://opensource.org/licenses/MIT",
        "url": SITE_URL + "/",
        "downloadUrl": RELEASES,
        "codeRepository": REPO,
        "sameAs": SAME_AS,
        "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
    }


def faq_pairs(body_html, url):
    """Question/answer pairs, read off the rendered page: an h2 ending in `?` and
    the first paragraph under it. One source for the page and for the JSON-LD."""
    pairs = []
    for m in re.finditer(r'<h2 id="([^"]+)">(.*?)</h2>(.*?)(?=<h2 id=|\Z)', body_html, re.S):
        anchor, question, rest = m.group(1), plain_inline(m.group(2)), m.group(3)
        if not question.endswith("?"):
            continue
        p = re.search(r"<p>(.*?)</p>", rest, re.S)
        if not p:
            continue
        answer = plain_inline(p.group(1))
        if answer:
            pairs.append({"question": question, "answer": answer, "anchor": anchor})
    return pairs


def faq_page(url, pairs):
    return {
        "@type": "FAQPage",
        "@id": url + "#faq",
        "url": url,
        "inLanguage": "en",
        "isPartOf": {"@type": "WebSite", "@id": SITE_URL + "/#website"},
        "mainEntity": [
            {"@type": "Question", "name": pair["question"],
             "acceptedAnswer": {"@type": "Answer", "text": pair["answer"]}}
            for pair in pairs
        ],
    }


def blog_node(posts):
    """The Blog the articles belong to, with each one named as a member.

    Built from the same frontmatter the pages are built from, so the node cannot
    describe an article the site does not serve, or miss one it does.
    """
    return {
        "@type": "Blog",
        "@id": SITE_URL + "/blog/#blog",
        "name": "midad articles",
        "description": ("Writing about how midad is built: the decisions that were hard, "
                        "the code they were made in, and what each one does not prove."),
        "url": SITE_URL + "/blog/",
        "inLanguage": "en",
        "publisher": ORGANIZATION,
        "isPartOf": {"@type": "WebSite", "@id": SITE_URL + "/#website"},
        "blogPost": [
            {"@type": "BlogPosting", "@id": page_url(post["src"]),
             "url": page_url(post["src"]), "headline": post["title"],
             "datePublished": post["date"]}
            for post in posts
        ],
    }


def blog_posting(page, url):
    """One article. Everything here is a fact from its frontmatter or its file."""
    node = {
        "@type": "BlogPosting",
        "@id": url + "#article",
        "headline": page.title,
        "description": page.description,
        "url": url,
        "mainEntityOfPage": {"@type": "WebPage", "@id": url},
        "inLanguage": "en",
        "datePublished": page.date,
        "dateModified": page.updated or page.date,
        "author": ORGANIZATION,
        "publisher": {**ORGANIZATION, "logo": {"@type": "ImageObject", "url": LOGO}},
        "isPartOf": {"@type": "Blog", "@id": SITE_URL + "/blog/#blog"},
        "about": {"@type": "SoftwareSourceCode", "name": "midad", "codeRepository": REPO,
                  "programmingLanguage": "midad", "softwareVersion": VERSION},
        "image": LOGO,
    }
    if page.tags:
        node["keywords"] = page.tags
    return node


def jsonld(builder, page):
    url = page_url(page.src)
    if is_blog(page.src):
        graph = ([blog_node(blog_posts()), website_node()]
                 if page.src == "blog/index.md" else [blog_posting(page, url)])
        graph.append(breadcrumb_list(builder.breadcrumbs(page.src), url))
        return {"@context": "https://schema.org", "@graph": graph}
    graph = [tech_article(page, url)]
    if page.src == "index.md":
        graph += [website_node(), software_source_code(), software_application()]
    if page.schema == "faq":
        pairs = faq_pairs(page.body_html, url)
        if pairs:
            graph.append(faq_page(url, pairs))
    graph.append(breadcrumb_list(builder.breadcrumbs(page.src), url))
    return {"@context": "https://schema.org", "@graph": graph}


# The facts block. Every reference page carries it, so a model that lands on
# any of them has the quotable facts without following a link.
def _bench_tables(section):
    """The markdown tables in one section of BENCHMARKS.md, as rows of cells."""
    tables, rows = [], []
    for line in section.splitlines():
        if line.startswith("|"):
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if all(set(c) <= set("-: ") for c in cells):
                continue
            rows.append(cells)
        elif rows:
            tables.append(rows)
            rows = []
    if rows:
        tables.append(rows)
    return tables


def _row(table, needle, column=-1):
    """The last cell of the row whose first cell contains `needle`, with its unit."""
    for cells in table[1:]:
        if cells and needle in cells[0]:
            parts = cells[column].split()
            number = "".join(ch for ch in parts[0] if ch.isdigit() or ch == ".")
            unit = parts[1] if len(parts) > 1 else ""
            try:
                return float(number), unit
            except ValueError:
                return None
    return None


def _us(row):
    """A measured time in microseconds, whatever unit the cell was written in."""
    value, unit = row
    return value * 1000 if unit == "ms" else value


def bench_facts():
    """The speed sentence in the sidebar, read out of BENCHMARKS.md at build time.

    A hand-written copy of these numbers is a number that can be published after
    the file has moved on, so the build reads the two tables it quotes and gives
    up on the numbers rather than guess if either table is not where it expects.
    """
    path = ROOT / "BENCHMARKS.md"
    cite = f'<a href="{REPO}/blob/main/BENCHMARKS.md">BENCHMARKS.md</a>'
    fallback = (f"Measured speed: the numbers, the method and the losses are in {cite}; "
                "this build could not read them out of the file.")
    try:
        text = path.read_text(encoding="utf-8")
    except OSError:
        return fallback

    def section(heading, end):
        start = text.find(heading)
        if start < 0:
            return ""
        stop = text.find(end, start)
        return text[start:stop if stop > 0 else len(text)]

    template = section("### After the render-path allocation fix", "\n## ")
    handler = section("## A route handler through the C ABI", "\n## ")
    template_tables = _bench_tables(template)
    handler_tables = _bench_tables(handler)
    if not template_tables or len(handler_tables) < 2:
        return fallback

    t, first, second = template_tables[0], handler_tables[0], handler_tables[1]
    cranelift = _row(t, "Cranelift backend")
    c_backend = _row(t, "C backend")
    go = _row(t, "Go ")
    node = _row(t, "Node ")
    interp = _row(first, "interpreted handler")
    compiled = _row(first, "map literal")
    go_first = _row(first, "Go, same work")
    go_second = _row(second, "Go, same work")
    if None in (cranelift, c_backend, go, node, interp, compiled, go_first, go_second):
        return fallback
    ratio = _us(interp) / _us(compiled)

    return (
        "Measured speed: on the repository's benchmarks, one 1-vCPU machine, a "
        f"50-row table template rendered 200,000 times took {cranelift[0]:.0f} ms with the "
        f"Cranelift backend and {c_backend[0]:.0f} ms with the C backend, against {go[0]:.0f} ms "
        f"for Go and {node[0]:.0f} ms for Node. A compiled route handler answered 200,000 "
        f"requests in {_us(compiled):.2f} us each against {_us(interp):.2f} us for the "
        f"interpreter on the same work, {ratio:.1f}x, while Go read {_us(go_first):.2f} us "
        f"on that box and {_us(go_second):.2f} us on another, so how close that row sits "
        f"to Go follows the machine. {cite} has the method, the losses and the workloads "
        "behind each number."
    )


def facts_block():
    return f"""<aside class="facts">
<div class="group-title">Facts about midad</div>
<dl>
<dt>What it is</dt><dd>midad is a programming language whose source files are Markdown: a
<code>.md</code> file with a <code>midad:</code> header is a program, the prose is its
documentation, and the fenced blocks are the code.</dd>
<dt>Version</dt><dd>{esc(VERSION)}, released as prebuilt binaries for Linux and macOS.</dd>
<dt>How it runs</dt><dd>The same file runs in the interpreter (<code>midad run</code>), or
compiles ahead of time to a native executable through a C backend or a Cranelift backend
(<code>midad build --native-all</code>). There is no runtime to install.</dd>
<dt>Measured speed</dt><dd>{bench_facts()}</dd>
<dt>License</dt><dd>MIT.</dd>
<dt>Source</dt><dd><a href="{REPO}">{REPO}</a></dd>
</dl>
</aside>"""


# ---------------------------------------------------------------------------
# the crawler files at the site root
# ---------------------------------------------------------------------------

REQUIRED_CRAWLERS = [
    "GPTBot", "OAI-SearchBot", "ChatGPT-User", "ClaudeBot", "Claude-User",
    "PerplexityBot", "Google-Extended", "Applebot-Extended", "CCBot",
    "Googlebot", "Bingbot",
]


def sitemap_xml(urls):
    lines = ['<?xml version="1.0" encoding="UTF-8"?>',
             '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">']
    for loc, lastmod in urls:
        lines.append("  <url>")
        lines.append(f"    <loc>{esc(loc)}</loc>")
        lines.append(f"    <lastmod>{lastmod}</lastmod>")
        lines.append("  </url>")
    lines.append("</urlset>")
    return "\n".join(lines) + "\n"


def robots_txt():
    lines = ["# midad documentation. Everything here is public: read it, quote it,",
             "# index it. The pages are for people and for language models alike.", ""]
    for bot in REQUIRED_CRAWLERS:
        lines += [f"User-agent: {bot}", "Allow: /", ""]
    lines += ["User-agent: *", "Allow: /", "",
              f"Sitemap: {SITE_URL}/sitemap.xml", ""]
    return "\n".join(lines)


# The install commands a model should be able to quote, and the page they have to
# come from. The build checks every one of them against that page's source, so
# llms.txt cannot name a command the install page no longer gives.
INSTALL_PAGE = "getting-started/install.md"
INSTALL_COMMANDS = [
    "cargo install midad --locked",
    "brew install midadlang/tap/midad",
]


def limits_sections():
    """How many areas docs/LIMITS.md records as not working yet."""
    text = (ROOT / "docs" / "LIMITS.md").read_text()
    return len(re.findall(r"^## ", text, re.M))


def llms_txt(pages):
    by_src = {p.src: p for p in pages}
    codes = [p for p in pages if p.src.startswith("reference/diagnostics/")]
    out = ["# midad", "", "> " + ONE_LINE, "", long_description(), "",
           f"Version {VERSION}. Repository: {REPO}. Documentation: {DOCS_URL}/. "
           "License: MIT. Every code example on these pages is executed by the build "
           "that produced them, and the output printed next to it is what it produced.", ""]
    out += ["## Install", "",
            "The commands the install page gives, verbatim. The build checks each one against "
            "that page, so a command that stops being there cannot be quoted here:",
            "", "```console"]
    out += [f"$ {command}" for command in INSTALL_COMMANDS]
    out += ["```", "",
            "Every way to install, including the release archive and a source checkout: "
            f"{DOCS_URL}/getting-started/install.html", ""]
    for section, items in NAV:
        out.append(f"## {section}")
        out.append("")
        for src, label in items:
            page = by_src.get(src)
            if page is None:
                continue
            out.append(f"- [{label}]({page_url(src)}): {page.description}")
        out.append("")
    out += ["## Diagnostics", "",
            f"- [Diagnostic codes]({DOCS_URL}/reference/diagnostics.html): all {len(codes)} "
            f"codes in one table, one page per code at {DOCS_URL}/reference/diagnostics/CODE.html "
            f"(for example {DOCS_URL}/reference/diagnostics/E0402.html)", ""]
    posts = blog_posts()
    if posts:
        out += ["## Articles", "",
                "How midad is built, one article per decision that was hard. Published here "
                "first; a copy elsewhere points back at these URLs as its canonical.", ""]
        for post in posts:
            syndicated = f" Copy: {post['devto']}" if post["devto"] else ""
            out.append(f"- [{post['title']}]({page_url(post['src'])}): {post['description']} "
                       f"Published {post['date']}.{syndicated}")
        out.append("")
    out += ["## Limits", "",
            f"What does not work yet is one page: {DOCS_URL}/limits.html, generated from "
            f"docs/LIMITS.md in the repository, {limits_sections()} sections long. It is the "
            "file to read before saying midad does something: it records what is missing, "
            "what is measured rather than assumed, and what is deliberately absent.", ""]
    faq = by_src.get("faq.md")
    if faq is not None:
        pairs = faq_pairs(faq.body_html, page_url("faq.md"))
        if pairs:
            out += ["## FAQ", ""]
            for pair in pairs:
                # whole sentences, up to a length a model can take in at once
                snippet = ""
                for sentence in re.split(r"(?<=[.!?]) ", pair["answer"]):
                    if snippet and len(snippet) + len(sentence) > 220:
                        break
                    snippet = (snippet + " " + sentence).strip()
                out.append(f"- [{pair['question']}]({page_url('faq.md')}#{pair['anchor']}): "
                           f"{make_description(snippet, 240)}")
            out.append("")
    return "\n".join(out).rstrip() + "\n"


MD_LINK = re.compile(r"\]\(([^)\s]+)\)")


def absolute_links(text, src):
    """Relative .md links in the source, as absolute documentation URLs."""
    def fix(m):
        href = m.group(1)
        if href.startswith(("http://", "https://", "#", "mailto:")):
            return m.group(0)
        path, sep, frag = href.partition("#")
        if not path.endswith(".md"):
            return m.group(0)
        target = resolve_src(src, path[:-3] + ".html")
        return "](" + page_url(target) + (sep + frag if sep else "") + ")"

    return MD_LINK.sub(fix, text)


LIB_FENCE = re.compile(r"^(`{3,})lib[ \t]+(\S+)[ \t]*\n\1[ \t]*$", re.S | re.M)


def expand_lib_fences(md):
    """A `lib` fence has no body in the page source; the file it names is the body.

    llms-full.txt is the page's own Markdown, so without this the six module pages
    reached a model as an empty code block where the module should be.
    """

    def repl(m):
        src = ROOT / m.group(2)
        if not src.is_file():
            return m.group(0)
        return "%smidad\n%s\n%s" % (m.group(1), src.read_text().rstrip("\n"), m.group(1))

    return LIB_FENCE.sub(repl, md)


def page_markdown(page):
    if page.generated:
        return html_to_text(page.body_html, page_url(page.src))
    return absolute_links(expand_lib_fences(page.raw.strip()), page.src)


def table_cell(text):
    return (text or "").replace("|", "\\|").replace("\n", " ").strip()


def llms_full(builder, pages):
    out = ["# midad documentation, full text", "",
           f"midad {VERSION}. Written by website/build.py from {REPO}; do not edit this file.",
           f"The same material as a described index: {SITE_URL}/llms.txt", "", "---", ""]
    for page in pages:
        if page.src.startswith("reference/diagnostics/"):
            continue
        out += [f"# {page.title}", "", f"<{page_url(page.src)}>", "",
                page_markdown(page), "", "---", ""]
    out += ["# Appendix: every diagnostic code", "",
            f"Each code also has its own page at {DOCS_URL}/reference/diagnostics/CODE.html.",
            "", "| code | severity | message | fix |", "| --- | --- | --- | --- |"]
    for code, row in sorted(builder.code_rows.items()):
        out.append(f"| {code} | {row['severity']} | {table_cell(row['message'])} | "
                   f"{table_cell(row['fix'])} |")
    return "\n".join(out) + "\n"


class _Markdown(HTMLParser):
    """Rendered HTML back to plain Markdown, for llms-full.txt."""

    def __init__(self, base_url):
        super().__init__(convert_charrefs=True)
        self.base = base_url
        self.parts = []
        self.pre = 0
        self.fenced = False
        self.skip = 0
        self.href = []

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag in ("script", "style"):
            self.skip += 1
        elif tag in ("h1", "h2", "h3", "h4", "h5", "h6"):
            self.parts.append("\n\n" + "#" * int(tag[1]) + " ")
        elif tag == "p":
            self.parts.append("\n\n")
        elif tag == "li":
            self.parts.append("\n- ")
        elif tag == "pre":
            self.pre += 1
        elif tag == "code":
            if self.pre:
                lang = a.get("class", "").replace("language-", "")
                self.parts.append("\n\n```" + lang + "\n")
                self.fenced = True
            else:
                self.parts.append("`")
        elif tag == "br":
            self.parts.append("\n")
        elif tag == "tr":
            self.parts.append("\n|")
        elif tag in ("td", "th"):
            self.parts.append(" ")
        elif tag == "a":
            self.href.append(a.get("href", ""))
            self.parts.append("[")
        elif tag in ("strong", "b"):
            self.parts.append("**")
        elif tag in ("em", "i"):
            self.parts.append("_")

    def handle_endtag(self, tag):
        if tag in ("script", "style"):
            self.skip = max(0, self.skip - 1)
        elif tag in ("h1", "h2", "h3", "h4", "h5", "h6", "p"):
            self.parts.append("\n")
        elif tag == "pre":
            self.pre = max(0, self.pre - 1)
        elif tag == "code":
            if self.fenced:
                self.parts.append("\n```\n")
                self.fenced = False
            else:
                self.parts.append("`")
        elif tag == "a":
            href = self.href.pop() if self.href else ""
            self.parts.append(f"]({urllib.parse.urljoin(self.base, href)})" if href else "]")
        elif tag in ("strong", "b"):
            self.parts.append("**")
        elif tag in ("em", "i"):
            self.parts.append("_")
        elif tag in ("td", "th"):
            self.parts.append(" |")

    def handle_data(self, data):
        if self.skip:
            return
        self.parts.append(data if self.pre else re.sub(r"\s+", " ", data))


def html_to_text(html, base_url):
    parser = _Markdown(base_url)
    parser.feed(html)
    parser.close()
    text = "".join(parser.parts)
    text = re.sub(r"[ \t]+\n", "\n", text)
    text = re.sub(r"\n{3,}", "\n\n", text)
    return text.strip()


# ---------------------------------------------------------------------------
# the gate: what a page must have before this build will write it
# ---------------------------------------------------------------------------


def audit_page(page, html):
    """Problems with one written page. Every message names the page."""
    where = "docs/" + page.src[:-3] + ".html"
    problems = []

    def bad(msg):
        problems.append(f"{where}: {msg}")

    if not page.title.strip():
        bad("the page has no title")
    if not re.search(r"<title>[^<]+</title>", html):
        bad("no <title>")
    h1s = len(re.findall(r"<h1[ >]", html))
    if h1s != 1:
        bad(f"expected exactly one <h1>, found {h1s}")
    prev = 0
    for m in re.finditer(r"<h([1-6])[ >]", html):
        level = int(m.group(1))
        if prev and level > prev + 1:
            bad(f"the heading order jumps from h{prev} to h{level}")
            break
        prev = level

    md = re.search(r'<meta name="description" content="([^"]*)">', html)
    if not md:
        bad("no meta description")
    elif not md.group(1).strip():
        bad("the meta description is empty")
    elif not 40 <= len(md.group(1)) <= 200:
        bad(f"the meta description is {len(md.group(1))} characters, outside 40-200")

    canon = re.search(r'<link rel="canonical" href="([^"]+)">', html)
    if not canon:
        bad("no canonical URL")
    elif canon.group(1) != page_url(page.src):
        bad(f"the canonical URL is {canon.group(1)}, not {page_url(page.src)}")

    for prop in ("og:type", "og:site_name", "og:title", "og:description", "og:url", "og:image"):
        if f'property="{prop}"' not in html:
            bad(f"no {prop} Open Graph tag")
    for name in ("twitter:card", "twitter:title", "twitter:description", "twitter:image"):
        if f'name="{name}"' not in html:
            bad(f"no {name} Twitter tag")

    blocks = re.findall(r'<script type="application/ld\+json">(.*?)</script>', html, re.S)
    if not blocks:
        bad("no JSON-LD block")
    for i, block in enumerate(blocks, start=1):
        try:
            data = json.loads(block)
        except Exception as e:
            bad(f"JSON-LD block {i} does not parse: {e}")
            continue
        if "@context" not in data or "@graph" not in data:
            bad(f"JSON-LD block {i} has no @context and @graph")
        for node in data.get("@graph", []):
            if not node.get("@type"):
                bad(f"JSON-LD block {i} has a node with no @type")

    if "<main" not in html or "<article" not in html:
        bad("no <main> or no <article>")
    if 'lang="en"' not in html:
        bad("<html> has no lang")
    for m in re.finditer(r"<table[^>]*>(.*?)</table>", html, re.S):
        if "<thead>" not in m.group(1):
            bad("a <table> has no <thead>")
            break
    for m in re.finditer(r"<pre[^>]*>(.*?)</pre>", html, re.S):
        body = m.group(1)
        if "<code" not in body:
            bad("a <pre> has no <code>")
            break
        if 'class="language-' not in body:
            bad("a code block carries no language class")
            break

    # A contents list is only worth having if the ids it names are on the page.
    # It was once built from a rewritten copy of the body while the page shipped
    # the original, which gave every generated page a contents list that went
    # nowhere; nothing else in the build noticed.
    toc = re.search(r'<details class="toc".*?</details>', html, re.S)
    if toc:
        ids = set(re.findall(r'id="([^"]+)"', html))
        for frag in re.findall(r'href="(?:[^"#]*)#([^"]+)"', toc.group(0)):
            if frag not in ids:
                bad(f"the contents list links to #{frag}, which is not an id on the page")
                break

    # Readable with JavaScript off: the content, the H1 and the JSON-LD are in
    # the markup, and no script puts them there.
    without_js = re.sub(r"<script(?![^>]*application/ld\+json)[^>]*>.*?</script>", "",
                        html, flags=re.S)

    def flat(text):
        return re.sub(r"\s+", " ", text).strip()

    if "<h1" not in without_js:
        bad("there is no H1 once the scripts are removed")
    elif esc(page.title) not in without_js:
        bad("the page title is not in the markup once the scripts are removed")
    body_text = flat(strip_tags(page.body_html))[:120]
    if body_text and body_text not in flat(strip_tags(without_js)):
        bad("the page body is not in the markup once the scripts are removed")
    if "application/ld+json" not in without_js:
        bad("the JSON-LD is not in the markup once the other scripts are removed")
    return problems


def check_blog(builder, pages):
    """The articles, checked against the one file each of them is.

    Everything an article needs downstream is generated from its frontmatter, so
    the only way any of it can be wrong is if something stopped reading that
    frontmatter. These checks are what notices: an article on disk that the index
    does not list, a canonical that is not its own URL, a date the sitemap or the
    structured data disagrees with, an article missing from llms.txt.
    """
    problems = []
    posts = blog_posts()
    if not posts:
        return problems
    root = builder.root
    by_src = {page.src: page for page in pages}
    index = by_src.get("blog/index.md")
    sitemap = (root / "sitemap.xml").read_text() if (root / "sitemap.xml").exists() else ""
    llms = (root / "llms.txt").read_text() if (root / "llms.txt").exists() else ""

    if index is None:
        problems.append("blog: there are articles on disk but no blog/index.md was written")
    for post in posts:
        page = by_src.get(post["src"])
        if page is None:
            problems.append(f"{post['src']}: the article is on disk but was not written as a page")
            continue
        if not 40 <= len(page.description) <= 200:
            problems.append(f"{post['src']}: its description is {len(page.description)} "
                            "characters, outside 40-200")
        if page_url(post["src"]) != SITE_URL + app_route_of(post["src"]):
            problems.append(f"{post['src']}: its canonical is {page_url(post['src'])}, "
                            "which is not the URL the app serves")
        block = re.search(rf"<loc>{re.escape(page_url(post['src']))}</loc>\s*"
                          r"<lastmod>([^<]+)</lastmod>", sitemap)
        if not block:
            problems.append(f"sitemap.xml: {post['src']} is not in it")
        elif block.group(1) != (post["updated"] or post["date"]):
            problems.append(f"sitemap.xml: {post['src']} says lastmod {block.group(1)}, "
                            f"and the article says {post['updated'] or post['date']}")
        if page_url(post["src"]) not in llms:
            problems.append(f"llms.txt: {post['src']} is not in it")
        if index is not None and f'href="{post["slug"]}.html"' not in index.body_html:
            problems.append(f"blog/index.html: {post['src']} is not linked from the index")
        # the structured data says what the article's own file says
        try:
            graph = json.loads(page.ld)["@graph"]
        except Exception:
            continue   # audit_page already reports a block that does not parse
        posting = next((node for node in graph if node.get("@type") == "BlogPosting"), None)
        if posting is None:
            problems.append(f"{post['src']}: its JSON-LD has no BlogPosting node")
            continue
        if posting.get("datePublished") != post["date"]:
            problems.append(f"{post['src']}: datePublished is {posting.get('datePublished')}, "
                            f"and the article says {post['date']}")
        if posting.get("headline") != post["title"]:
            problems.append(f"{post['src']}: the headline and the frontmatter title disagree")

    # the blog index describes exactly the articles that exist
    if index is not None:
        listed = set(re.findall(r'href="([^"]+)\.html"', index.body_html))
        listed = {name for name in listed if name in {post["slug"] for post in posts}}
        for post in posts:
            if post["slug"] not in listed:
                problems.append(f"blog/index.html: {post['slug']} is missing")
    return problems


def check_site(builder, pages):
    """The files and the cross-references, checked against what was written."""
    problems = []
    root, out = builder.root, builder.out

    # The og:image every page head advertises has to be a PNG where Pages
    # serves it. A file in the repository is not the claim; the artifact is.
    shipped_logo = PUBLIC / "assets" / "og-image.png"
    if not shipped_logo.exists():
        problems.append(f"og:image: {LOGO} is advertised but nothing ships at "
                        f"{os.path.relpath(shipped_logo, ROOT)}")
    elif shipped_logo.read_bytes()[:8] != b"\x89PNG\r\n\x1a\n":
        problems.append(f"og:image: {LOGO} ships "
                        f"{os.path.relpath(shipped_logo, ROOT)}, which is not a PNG")
    for name in ("favicon-32.png", "docs.css"):
        if not (PUBLIC / "assets" / name).exists():
            problems.append(f"assets/{name}: advertised in every page head, not shipped")

    for name in ROOT_OUTPUTS:
        path = root / name
        if not path.exists():
            problems.append(f"{name}: missing at the site root")
        elif not path.read_text().strip():
            problems.append(f"{name}: empty")

    robots = root / "robots.txt"
    if robots.exists():
        text = robots.read_text()
        for bot in REQUIRED_CRAWLERS:
            if f"User-agent: {bot}" not in text:
                problems.append(f"robots.txt: does not name {bot}")
        if f"Sitemap: {SITE_URL}/sitemap.xml" not in text:
            problems.append("robots.txt: no Sitemap line pointing at sitemap.xml")

    sitemap = root / "sitemap.xml"
    locs = []
    if sitemap.exists():
        text = sitemap.read_text()
        locs = re.findall(r"<loc>([^<]+)</loc>", text)
        if not re.search(r"<lastmod>\d{4}-\d{2}-\d{2}</lastmod>", text):
            problems.append("sitemap.xml: no <lastmod> on any url")
        for loc in locs:
            if loc == SITE_URL + "/":
                # the landing page is the one file at the root this build does not
                # write: it is committed, so check the committed tree for it
                if not (SITE_ROOT / "index.html").exists():
                    problems.append("sitemap.xml: the site root has no index.html")
                continue
            if loc == SITE_URL + "/ar/":
                # /ar/ is committed as well, and the determinism rebuild runs
                # against an empty root, so check the committed tree for it
                if not (SITE_ROOT / "ar" / "index.html").exists():
                    problems.append("sitemap.xml: the site root has no ar/index.html")
                continue
            path = url_to_file(root, out, loc)
            if path is None:
                problems.append(f"sitemap.xml: {loc} is not a URL this site serves")
            elif not path.exists():
                problems.append(f"sitemap.xml: {loc} has no file ({path.relative_to(root)})")

    in_sitemap = set(locs)
    for url in [SITE_URL + "/"] + [page_url(p.src) for p in pages]:
        if url not in in_sitemap:
            problems.append(f"sitemap.xml: {url} is missing from the sitemap")
    for path in sorted(out.rglob("*.html")):
        rel = path.relative_to(out).as_posix()
        if rel == "404.html":
            continue
        if rel.startswith("blog/"):
            # an article is served at /blog/slug/, not under /docs/
            slug = rel[len("blog/"):-len(".html")]
            url = SITE_URL + "/blog/" if slug == "index" else SITE_URL + f"/blog/{slug}/"
        elif rel.startswith("changelog/"):
            # a changelog entry is served at /changelog/slug/, not under /docs/
            slug = rel[len("changelog/"):-len(".html")]
            url = SITE_URL + "/changelog/" if slug == "index" else SITE_URL + f"/changelog/{slug}/"
        else:
            url = DOCS_URL + "/" if rel == "index.html" else f"{DOCS_URL}/{rel}"
        if url not in in_sitemap:
            problems.append(f"sitemap.xml: {url} is on disk but not in the sitemap")

    full = root / "llms-full.txt"
    if full.exists():
        text = full.read_text()
        for page in pages:
            if page.src.startswith("reference/diagnostics/"):
                continue
            if f"<{page_url(page.src)}>" not in text:
                problems.append(f"llms-full.txt: {page_url(page.src)} is not in it")
    index = root / "llms.txt"
    if index.exists() and not index.read_text().startswith("# midad"):
        problems.append("llms.txt: does not start with an # midad heading")
    if index.exists():
        text = index.read_text()
        install = (CONTENT / INSTALL_PAGE).read_text()
        for command in INSTALL_COMMANDS:
            if command not in install:
                problems.append(f"llms.txt: quotes `{command}`, which the install page "
                                f"({INSTALL_PAGE}) does not give")

    # Two pages with one title, or one description, are two pages a search engine
    # has to choose between; the choice is not the site's to leave to it.
    titles, descriptions = {}, {}
    for page in pages:
        title_key = page.title.strip().lower()
        desc_key = page.description.strip().lower()
        if title_key in titles:
            problems.append(f"{page.src}: the title {page.title!r} is also {titles[title_key]}'s")
        titles.setdefault(title_key, page.src)
        if desc_key and desc_key in descriptions:
            problems.append(f"{page.src}: the description is also {descriptions[desc_key]}'s")
        descriptions.setdefault(desc_key, page.src)

    manifest_path = out / "search-index.json"
    if not manifest_path.exists():
        problems.append("search-index.json: missing")
        return problems
    try:
        manifest = json.loads(manifest_path.read_text())
    except Exception as e:
        problems.append(f"search-index.json: does not parse: {e}")
        return problems
    listed = {row.get("u") for row in manifest}
    for page in pages:
        u = "" if page.src == "index.md" else rel_href("index.md", page.src[:-3] + ".html")
        if u not in listed:
            problems.append(f"search-index.json: {u or 'docs/'} is missing from the search index")
    shard_dir = out / "search"
    if not shard_dir.exists():
        problems.append("search/: no shards were written")
        return problems
    for name in sorted({row.get("k") for row in manifest}):
        path = shard_dir / f"{name}.json"
        if not path.exists():
            problems.append(f"search/{name}.json: missing")
            continue
        try:
            rows = json.loads(path.read_text())
        except Exception as e:
            problems.append(f"search/{name}.json: does not parse: {e}")
            continue
        if not rows:
            problems.append(f"search/{name}.json: empty")
        if not any(row.get("x") for row in rows):
            problems.append(f"search/{name}.json: no page text in it")
    return problems


def url_to_file(root, out, url):
    if url == SITE_URL + "/":
        return root / "index.html"
    if url == SITE_URL + "/launch/":
        return root / "launch" / "index.html"
    if url == SITE_URL + "/ar/":
        return root / "ar" / "index.html"
    if url.startswith(SITE_URL + "/blog/") or url.startswith(SITE_URL + "/changelog/"):
        # an article and a changelog entry are served at /blog/slug/ and
        # /changelog/slug/; the static tree holds them at docs/<section>/slug.html,
        # which is the file the build wrote
        rest = url[len(SITE_URL) + 1:].strip("/")
        if rest in ("blog", "changelog"):
            return out / rest / "index.html"
        return out / (rest + ".html")
    if url.startswith(DOCS_URL + "/"):
        rest = url[len(DOCS_URL) + 1:]
        return out / (rest or "index.html")
    return None


# ---------------------------------------------------------------------------
# main
# ---------------------------------------------------------------------------


def default_midad():
    for candidate in (ROOT / "target" / "release" / "midad", ROOT / "target" / "debug" / "midad"):
        if candidate.exists():
            return str(candidate)
    return "midad"


def compare_trees(a, b):
    """Differences between two directory trees, as a list of strings."""
    diffs = []
    files_a = {p.relative_to(a) for p in a.rglob("*") if p.is_file()}
    files_b = {p.relative_to(b) for p in b.rglob("*") if p.is_file()}
    for rel in sorted(files_a - files_b):
        diffs.append(f"only in the working tree: {rel}")
    for rel in sorted(files_b - files_a):
        diffs.append(f"only in the committed site: {rel}")
    for rel in sorted(files_a & files_b):
        if (a / rel).read_bytes() != (b / rel).read_bytes():
            diffs.append(f"differs: {rel}")
    return diffs


def check_landing_version():
    """site/landing.html has no build step, so its version badge is checked here."""
    text = (ROOT / "site" / "landing.html").read_text()
    marks = re.findall(r'<span[^>]*class="[^"]*\bver\b[^"]*"[^>]*>(.*?)</span>', text, re.S)
    if len(marks) < 2:
        sys.exit("site/landing.html: expected the version badge and the footer to carry "
                 'class="ver" so the build can check them')
    for mark in marks:
        for v in re.findall(r"(\d+\.\d+\.\d+)", mark):
            if v != VERSION:
                sys.exit(f"site/landing.html says v{v} and Cargo.toml says {VERSION}: "
                         f"update the landing page's version badge")


def run_build(midad, root):
    """One complete build into `root`. Returns the builder, its pages and the problems."""
    builder = Builder(midad, root)
    builder.load_content()
    builder.build_generated()
    for src, page in builder.pages.items():
        builder.render_page(page)
    pages = builder.write_site()
    examples = sum(p.examples for p in builder.pages.values())
    return builder, pages, examples, builder.problems + check_site(builder, pages) + check_blog(builder, pages)


def print_failures(builder, problems):
    if builder.failures:
        print("\nexample failures:", file=sys.stderr)
        for f in builder.failures:
            print("  " + f, file=sys.stderr)
    if problems:
        print("\nthis page is missing something a search engine or a model needs:",
              file=sys.stderr)
        for problem in problems:
            print("  " + problem, file=sys.stderr)
        print(f"  ({len(problems)} problems)", file=sys.stderr)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--midad", default=None)
    ap.add_argument("--check", action="store_true",
                    help="build twice into two temp dirs and fail unless the bytes match")
    ap.add_argument("--out", default=None, help="the site root to write into (default: site/)")
    args = ap.parse_args()

    midad_path = args.midad or default_midad()
    midad_path = str(pathlib.Path(midad_path).resolve())
    midad = Midad(midad_path)
    binary_version = midad.version.split(" ", 1)[1] if " " in midad.version else midad.version
    if binary_version != VERSION:
        sys.exit(f"this binary is {binary_version} and Cargo.toml says {VERSION}: "
                 f"build midad from this checkout, or the site would document the wrong version")
    print(f"midad: {midad.path} ({midad.version})")
    check_landing_version()

    if args.check:
        # Determinism: the same tree, built twice, has to produce the same bytes.
        # This is what the old committed-vs-fresh gate was protecting; the
        # output is no longer committed, so the build proves it here instead.
        roots = [pathlib.Path(tempfile.mkdtemp(prefix=f"midad-build-{n}-")) / "site"
                 for n in ("a", "b")]
        built = []
        for root in roots:
            builder, pages, examples, problems = run_build(midad, root)
            if builder.failures or problems:
                print_failures(builder, problems)
                return 1
            built.append((builder, pages, examples))
        diffs = compare_trees(roots[0], roots[1])
        if diffs:
            print("\ntwo builds of the same tree do not match:", file=sys.stderr)
            for d in diffs[:40]:
                print("  " + d, file=sys.stderr)
            print(f"  ({len(diffs)} differences)", file=sys.stderr)
            return 1
        builder, pages, examples = built[0]
        print(f"two builds of the same tree are byte for byte identical: {len(pages)} pages "
              f"({len(builder.generated)} generated), {examples} examples, all checks passed")
        return 0

    root = pathlib.Path(args.out) if args.out else SITE_ROOT
    builder, pages, examples, problems = run_build(midad, root)
    print(f"wrote {len(pages)} pages ({len(builder.generated)} generated), ran {examples} "
          f"examples, into {builder.root}")
    if builder.failures or problems:
        print_failures(builder, problems)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
