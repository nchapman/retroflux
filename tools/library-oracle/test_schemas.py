"""Test offline (optionally set ESDE to a local git checkout), or validate files:

    python3 -B tools/library-oracle/test_schemas.py gamelist path/to/gamelist.xml

Accepts alternativeEmulator and loadExclusive siblings for their respective profiles.
Rejects DTDs, processing instructions and namespaces. Includes, paths, variables
and commands are data only. Diagnostics refer to normalized XML.
"""

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import unittest
import xml.etree.ElementTree as ET


REVISION = "0b2897d7d266607cf239138e0a374a4f69a814ed"
SCHEMAS = Path(__file__).resolve().parents[2] / "schemas/es-de"
PROFILES = ("gamelist", "es_systems", "theme", "capabilities")


class PlainXML(ET.TreeBuilder):
    def doctype(self, name, pubid, system):
        raise ValueError("DTDs are forbidden")

    def pi(self, target, text):
        raise ValueError("processing instructions are forbidden")

    def start_ns(self, prefix, uri):
        raise ValueError("namespaces are forbidden")


def parse(text):
    return ET.fromstring(text, parser=ET.XMLParser(target=PlainXML()))


def document(profile, data):
    text = data.decode("utf-8-sig")
    declaration = re.match(r"<\?xml\s[^<>?]*\?>", text)
    if declaration and "encoding" in declaration[0]:
        if not re.search(r"encoding\s*=\s*['\"]utf-8['\"]", declaration[0], re.I):
            raise ValueError("expected UTF-8 XML declaration")
    if "\0" in text:
        raise ValueError("expected UTF-8 XML")
    try:
        return parse(text)
    except ET.ParseError:
        # Preserve the declaration outside the temporary fragment container.
        if profile not in ("gamelist", "es_systems"):
            raise
        pos = declaration.end() if declaration else 0
        parts = parse(text[:pos] + "<fragment>" + text[pos:] + "</fragment>")
        if len(parts) != 2:
            raise
        outside = (parts.text, parts[0].tail, parts[1].tail)
        if any((s or "").strip(" \t\r\n") for s in outside):
            raise
        tags = {p.tag for p in parts}
        if profile == "gamelist" and tags == {"gameList", "alternativeEmulator"}:
            root = parts.find("gameList")
            root.append(parts.find("alternativeEmulator"))
            return root
        if profile == "es_systems" and tags == {"systemList", "loadExclusive"}:
            marker = parts.find("loadExclusive")
            if not (marker.attrib or len(marker) or (marker.text or "").strip(" \t\r\n")):
                return parts.find("systemList")
        raise


def validate(profile, data):
    root = document(profile, data)
    if profile == "es_systems":
        # XSD 1.0 cannot condition an attribute on the sibling count.
        for system in root.findall("system"):
            commands = system.findall("command")
            if len(commands) > 1 and any("label" not in c.attrib for c in commands):
                raise ValueError("multiple commands require a label on each command")

    # Only the sanitized tree and a fixed local schema reach libxml2. --nonet
    # alone would not protect against references to local files.
    result = subprocess.run(
        ["xmllint", "--nonet", "--noout", "--schema", SCHEMAS / f"{profile}.xsd", "-"],
        input=ET.tostring(root, encoding="utf-8"), capture_output=True,
    )
    if result.returncode == 3:
        raise ValueError(result.stderr.decode(errors="replace").strip())
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace").strip())


class SchemaTests(unittest.TestCase):
    def rejects(self, profile, *examples):
        for xml in examples:
            with self.subTest(xml=xml), self.assertRaises((ValueError, ET.ParseError)):
                validate(profile, xml.encode())

    def test_gamelist(self):
        alt = '<alternativeEmulator><label>A &amp; B</label></alternativeEmulator>'
        entries = '''<game><name>Example</name><path>./a.zip</path><players>1-2</players>
            <rating>0.7</rating><releasedate>19860101</releasedate><playtime>300</playtime>
            <lastplayed>20241231T235959</lastplayed><screen>other</screen></game>
            <launchOnOtherScreen>false</launchOnOtherScreen>
            <folder><path>./b</path><kidgame>true</kidgame><folderlink>c.zip</folderlink></folder>'''
        for xml in ('<gameList/>', f'<gameList>{entries}{alt}</gameList>',
                    f'<?xml version="1.0"?>\n{alt}<!-- note --><gameList>{entries}</gameList>',
                    f'<gameList/>{alt}'):
            validate("gamelist", xml.encode())
        self.rejects(
            "gamelist",
            f'{alt}<gameList>{alt}</gameList>',
            f'{alt}junk<gameList/>',
            '<alternativeEmulator/><gameList/>',
            '<gameList/><extra/>',
            '<gameList><game/></gameList>',
            '<gameList><game><path>  </path></game></gameList>',
            '<gameList><folder><path>./a</path><playcount>1</playcount></folder></gameList>',
            f'<gameList>{entries}<game><path>./a.zip</path></game></gameList>',
        )
        for field in ('<unknown/>', '<folderlink>x</folderlink>', '<favorite>1</favorite>',
                      '<rating>1.1</rating>', '<releasedate>20241301</releasedate>',
                      '<lastplayed>20240101T240000</lastplayed>', '<playcount>-1</playcount>',
                      '<screen>both</screen>', '<path>./b</path>', '<name id="1"/>'):
            self.rejects("gamelist", f'<gameList><game><path>./a</path>{field}</game></gameList>')

    def test_systems(self):
        xml = '''<systemList><system><name>demo</name><fullname>Demo</fullname>
            <systemsortname>A</systemsortname><path>%ROMPATH%/demo</path>
            <extension>.zip, .ZIP .</extension><command>run</command></system></systemList>'''
        validate("es_systems", xml.encode())
        commands = '<command label="A">run</command><command label="B">run2</command>'
        multi = xml.replace('<command>run</command>', commands)
        validate("es_systems", ('<loadExclusive/>' + multi).encode())
        self.rejects("es_systems", '<systemList/>', '<loadExclusive bad="1"/>' + xml,
                     xml.replace('<name>demo</name>', ''), xml.replace('Demo', ' '),
                     xml.replace('.zip', 'zip'), xml.replace('run', ''),
                     xml.replace('</system>', '<extra/></system>'),
                     multi.replace(' label="B"', ''), multi.replace('"B"', '"A"'))

    def test_external_resources(self):
        self.rejects("gamelist", '<!DOCTYPE gameList SYSTEM "file:///missing"><gameList/>',
                     '<!DOCTYPE gameList [<!ENTITY a "hello">]><gameList/>',
                     '<?xml-stylesheet href="file:///missing"?><gameList/>',
                     '<gameList xmlns:xi="http://www.w3.org/2001/XInclude">'
                     '<xi:include href="file:///missing"/></gameList>')

    @unittest.skipUnless(os.getenv("ESDE"), "set ESDE to test the pinned system lists")
    def test_pinned_systems(self):
        def git(*args):
            return subprocess.check_output(["git", "--no-lazy-fetch", "-C", os.environ["ESDE"], *args])

        # The two metadata declarations are separate contracts. Catch a
        # newly added or removed field even if our example XML never uses it.
        source = git("cat-file", "blob", f"{REVISION}:es-app/src/MetaData.cpp").decode()
        schema = ET.parse(SCHEMAS / "gamelist.xsd")
        for kind in ("game", "folder"):
            body = source.split(f"MetaDataDecl {kind}Decls[] {{", 1)[1].split("};", 1)[0]
            fields = re.findall(r'\{"(\w+)",\s+MD_', body)
            decl = schema.find(f"{{*}}complexType[@name='{kind}']")
            self.assertTrue(fields)
            self.assertEqual([e.get("name") for e in decl.findall("{*}all/{*}element")],
                             ["path", *fields])

        files = git("ls-tree", "-r", "--name-only", REVISION, "resources/systems").splitlines()
        systems = [f.decode() for f in files if f.endswith(b"/es_systems.xml")]
        self.assertEqual(len(systems), 7)
        for path in systems:
            with self.subTest(path=path):
                validate("es_systems", git("cat-file", "blob", f"{REVISION}:{path}"))


if __name__ == "__main__":
    if len(sys.argv) == 1:
        unittest.main()
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument("files", nargs="+", type=Path, help="UTF-8 XML file(s)")
    args = parser.parse_args()
    for path in args.files:
        try:
            validate(args.profile, path.read_bytes())
        except (OSError, ValueError, ET.ParseError, RecursionError, RuntimeError) as error:
            parser.exit(1, f"{path}: {error}\n")
        print(f"{path}: valid ({args.profile})")
