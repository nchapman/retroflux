"""Check strict theme profiles offline. Use -u to regenerate vocabulary from Rust."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/retroflux-theme/src"
SCHEMAS = ROOT / "schemas/es-de"
REVISION = "0b2897d7d266607cf239138e0a374a4f69a814ed"
LISTS = {"LANGUAGES": "Languages", "ASPECTS": "AspectRatios", "FONTS": "FontSizes",
         "BUILTINS": "TransitionAnimations", "MEDIA": "MediaTypes", "ROUTES": "Transitions"}


def pinned_vocabulary():
    source = subprocess.check_output([
        "git", "--no-lazy-fetch", "-C", os.environ["ESDE"], "cat-file", "blob",
        f"{REVISION}:es-core/src/ThemeData.cpp",
    ]).decode()

    def declaration(name):
        return source.split(f"ThemeData::s{name}", 1)[1].split(";", 1)[0]

    def entries(name):
        # Match both nested initializer braces on the first property of each component.
        body = declaration(name)
        groups = re.split(r'\{"(\w+)",\s*\{(?=\{)', body)
        for tag, group in zip(groups[1::2], groups[2::2]):
            for key, value in re.findall(r'\{"(\w+)", ("?\w+"?)\}', group):
                yield (tag, key), value.strip('"')

    types = {"NORMALIZED_PAIR": "Pair", "STRING": "String", "COLOR": "Color", "PATH": "Path",
             "FLOAT": "Float", "UNSIGNED_INTEGER": "Uint", "BOOLEAN": "Bool"}
    props = {key: types[value] for key, value in entries("ElementMap")}
    attrs = dict(entries("PropertyAttributeMap"))
    lists = {key: re.findall(r'\{"([^"]+)"', declaration("Supported" + name))
             for key, name in LISTS.items()}
    return props, attrs, lists


def xsd_vocabulary():
    schema = ET.parse(SCHEMAS / "theme.xsd")
    types = {node.get("name"): node for node in schema.findall("{*}complexType")}
    props, attrs = {}, {}
    for component in types["View"].findall("{*}choice/{*}element"):
        for prop in types[component.get("type")].findall("{*}choice/{*}element"):
            key = component.get("name"), prop.get("name")
            extension = prop.find("{*}complexType/{*}simpleContent/{*}extension")
            if extension is None:
                props[key] = prop.get("type")
            else:
                props[key] = extension.get("base")
                attrs[key] = extension.find("{*}attribute").get("name")
    return props, attrs


def compare(label, expected, actual):
    for key in sorted(expected.keys() | actual.keys()):
        if expected.get(key) != actual.get(key):
            raise SystemExit(f"{label} {key}: {actual.get(key)!r} != "
                             f"ThemeData.cpp {REVISION[:7]} {expected.get(key)!r}")


def strings(source):
    return re.findall(r'"([^"\n]+)"', source)


def rust_vocabulary():
    source = (SRC / "schema.rs").read_text()
    attrs = {(c, p): a for c, p, a in re.findall(
        r'\("(\w+)", "(\w+)"\) => Some\("(\w+)"\)', source
    )}
    # Match the grouped arms of properties(), including rustfmt's braced RHS.
    tags = re.findall(r'"(\w+)" => \|key\| match key \{(.*?)_ => None', source, re.S)
    props = {}
    for tag, body in tags:
        for keys, kind in re.findall(r'(["\w\s|]+)=>\s*\{?\s*Some\((\w+)\)', body):
            for key in strings(keys):
                props[tag, key] = kind
    vocabulary = strings(source.split("fn properties")[1])
    if len(props) != 472 or attrs.keys() - props.keys() or len(vocabulary) != len(props) + len(tags):
        raise ValueError("check schema.rs vocabulary extraction against pinned ThemeData.cpp")
    source = (SRC / "manifest.rs").read_text()
    lists = {key: strings(source.split(f"const {key}:")[1].split(";")[0]) for key in LISTS}
    return props, attrs, lists


def components(props, attrs):
    tags = dict.fromkeys(tag for tag, _ in props)
    yield '  <xs:complexType name="View">'
    yield '    <xs:choice minOccurs="0" maxOccurs="unbounded">'
    for tag in tags:
        yield f'      <xs:element name="{tag}" type="{tag}"/>'
    yield '    </xs:choice>'
    yield '    <xs:attribute name="name" type="Views" use="required"/>'
    yield '  </xs:complexType>'
    for tag in tags:
        yield f'  <xs:complexType name="{tag}">'
        yield '    <xs:choice minOccurs="0" maxOccurs="unbounded">'
        for (component, key), value in props.items():
            if component != tag:
                continue
            attr = attrs.get((tag, key))
            if not attr:
                yield f'      <xs:element name="{key}" type="{value}"/>'
                continue
            yield f'      <xs:element name="{key}">'
            yield f'        <xs:complexType><xs:simpleContent><xs:extension base="{value}">'
            yield f'          <xs:attribute name="{attr}" type="Value" use="required"/>'
            yield '        </xs:extension></xs:simpleContent></xs:complexType>'
            yield '      </xs:element>'
        yield '    </xs:choice>'
        yield '    <xs:attributeGroup ref="Named"/>'
        yield '  </xs:complexType>'


def manifest(lists):
    for kind in ("Language", "Aspect", "Font", "Builtin"):
        yield f'  <xs:simpleType name="{kind}">'
        yield '    <xs:restriction base="xs:string">'
        for entry in lists[kind.upper() + "S"]:
            yield f'      <xs:enumeration value="{entry}"/>'
        yield '    </xs:restriction>'
        yield '  </xs:simpleType>'
    media = '(' + '|'.join(lists["MEDIA"]) + ')'
    yield '  <xs:simpleType name="Media">'
    yield '    <xs:restriction base="xs:token">'
    yield f'      <xs:pattern value="{media}([ ,]+{media})*"/>'
    yield '    </xs:restriction>'
    yield '  </xs:simpleType>'
    yield '  <xs:group name="Routes">'
    yield '    <xs:choice>'
    for route in lists["ROUTES"]:
        yield f'      <xs:element name="{route}" type="Animation"/>'
    yield '    </xs:choice>'
    yield '  </xs:group>'


def check_generated(name, lines, update):
    path = SCHEMAS / f"{name}.xsd"
    current = path.read_text()
    start = current.index("\n", current.index("<!-- Generated by")) + 1
    end = current.index("  <!-- End generated -->", start)
    expected = current[:start] + "\n".join(lines) + "\n" + current[end:]
    if current != expected:
        if not update:
            raise SystemExit(f"{path} out of date; run {__file__} -u")
        path.write_text(expected)


def validate(name, *, xml, valid=True):
    cmd = ["xmllint", "--nonet", "--noout", "--schema", SCHEMAS / f"{name}.xsd"]
    result = subprocess.run(cmd + ["-"], input=xml, text=True, capture_output=True)
    # Exit 3 specifically means validation failed, not a broken schema or XML.
    if result.returncode != (0 if valid else 3):
        raise SystemExit(f"expected valid={valid}: {xml}\n{result.stderr}")


def test_examples():
    validate("theme", xml='''<theme><variables><dir>./art</dir></variables>
      <variant name="all"><aspectRatio name="4:3, 16:9">
        <language name="en_US"><include>${dir}/${system.theme}.xml</include></language>
        <view name="system, gamelist"><image name="a,b"><pos>${x} 0</pos>
          <color>${rgb}ff</color><size>0.5 1</size><visible>1</visible><zIndex>-1.5</zIndex></image>
          <helpsystem name="help"><customButtonIcon button="a">a.svg</customButtonIcon></helpsystem>
        </view></aspectRatio></variant></theme>''')
    for child in ('<image/>', '<text extra="true" name="t"/>', '<imag name="i"/>',
                  '<image name="i"><visible>yes</visible></image>',
                  '<image name="i"><zIndex>2e3</zIndex></image>',
                  '<image name="i"><zIndex>12px</zIndex></image>',
                  '<carousel name="c"><itemsAfterCenter>0x10</itemsAfterCenter></carousel>',
                  '<image name="i"><fontPath>x</fontPath></image>',
                  '<text name="t"><color>12345</color></text>',
                  '<text name="t"><pos>0</pos></text>', '<sound name="s"><path/></sound>',
                  '<badges name="b"><folderLinkSize>0.48 0.5</folderLinkSize></badges>',
                  '<badges name="b"><customBadgeIcon>icon</customBadgeIcon></badges>'):
        validate("theme", xml=f'<theme><view name="system">{child}</view></theme>', valid=False)
    for child in ('<feature/>', '<view name="detail"/>', '<variant/>', '<include path="a"/>',
                  '<fontSize name="small"><view name="system"/></fontSize>'):
        validate("theme", xml=f'<theme>{child}</theme>', valid=False)

    validate("capabilities", xml='<themeCapabilities/>')
    validate("capabilities", xml='''<themeCapabilities><language>en_US</language>
      <variant name="a"><label language="en_US">A</label><override><trigger>noMedia</trigger>
      <mediaType>cover, video</mediaType><useVariant>b</useVariant></override></variant>
      <variant name="b"/><transitions name="t"><startupToSystem>slide</startupToSystem></transitions>
      </themeCapabilities>''')
    for child in ('<aspectRatio>5:6</aspectRatio>', '<fontSize>tiny</fontSize>', '<variant/>',
                  '<fontSize>large</fontSize>' * 2, '<aspectRatio>4:3</aspectRatio>' * 2,
                  '<language>en_US</language>' * 2,
                  '<suppressTransitionProfiles><entry>builtin-slide</entry></suppressTransitionProfiles>' * 2,
                  '<variant name="a"/><variant name="a"/>', '<language>en</language>',
                  '<variant name="v"><override><trigger>noVideos</trigger>'
                  '<useVariant>unknown</useVariant></override></variant>',
                  '<transitions name="x"><label>X</label></transitions>',
                  '<transitions name="x"><systemToSystem>spin</systemToSystem></transitions>'):
        validate("capabilities", xml=f'<themeCapabilities>{child}</themeCapabilities>', valid=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-u", action="store_true", help="update generated sections")
    args = parser.parse_args()
    props, attrs, lists = rust_vocabulary()
    if os.getenv("ESDE"):
        pinned_props, pinned_attrs, pinned_lists = pinned_vocabulary()
        compare("Rust property", pinned_props, props)
        compare("Rust attribute", pinned_attrs, attrs)
        compare("Rust capability", pinned_lists, lists)
        lists = pinned_lists
    check_generated("theme", components(props, attrs), args.u)
    check_generated("capabilities", manifest(lists), args.u)
    if os.getenv("ESDE"):
        schema_props, schema_attrs = xsd_vocabulary()
        compare("XSD property", pinned_props, schema_props)
        compare("XSD attribute", pinned_attrs, schema_attrs)
        print(f"Verified {len(schema_props)} properties, attributes and capability lists at {REVISION[:7]}")
    test_examples()
    print("Theme schema vocabulary and examples passed")
    if os.getenv("THEME"):
        root = Path(os.environ["THEME"]).resolve()
        files = sorted(set(root.rglob("*.xml")) - {root / "capabilities.xml"})
        if root / "theme.xml" not in files:
            raise SystemExit(f"no theme.xml under {root}")
        validator = ROOT / "tools/library-oracle/test_schemas.py"
        result = subprocess.run([sys.executable, "-B", validator, "theme", *files,
                                 "--capabilities", root / "capabilities.xml"], stdout=subprocess.DEVNULL)
        if result.returncode:
            raise SystemExit(result.returncode)
        print(f"Validated capabilities.xml and {len(files)} theme files in {root}")
