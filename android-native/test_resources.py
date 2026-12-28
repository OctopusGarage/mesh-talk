"""Keep Android account languages and recovery instructions complete without an SDK."""

import json
from pathlib import Path
import re
import unittest
from xml.etree import ElementTree

PROJECT = Path(__file__).resolve().parent
MAIN = PROJECT / "app/src/main"
SOURCE = MAIN / "java/org/octopusgarage/meshtalk"
LOCALES = {
    "en": "values",
    "es": "values-es",
    "pt-BR": "values-pt-rBR",
    "ja": "values-ja",
    "ko": "values-ko",
    "zh-Hans": "values-zh",
    "zh-Hant": "values-b+zh+Hant",
    "yue": "values-b+yue",
}


def read_strings(directory):
    result = {}
    for file in directory.glob("*.xml"):
        for item in ElementTree.parse(file).getroot().findall("string"):
            if item.get("translatable") == "false":
                continue
            key = item.attrib["name"]
            text = "".join(item.itertext()).strip()
            if key in result or not text:
                raise ValueError(f"{file} contains an empty or duplicate string {key}")
            result[key] = text
    return result


def arguments(strings):
    # Translators can reorder indexed arguments but cannot lose one or change its type.
    return {key: sorted(re.findall(r"%\d+\$[a-zA-Z]", text)) for key, text in strings.items()}


class AndroidResources(unittest.TestCase):
    def test_every_selectable_locale_has_the_same_keys_and_arguments(self):
        # A language name can contain parentheses, so take the complete declaration.
        declaration = (SOURCE / "AccountAppearance.kt").read_text(encoding="utf-8")
        choices = declaration.split("val languages = linkedMapOf(", 1)[1].split("\n)", 1)[0]
        self.assertEqual(set(LOCALES), set(re.findall(r'"([^"]+)"\s+to\s+"', choices)))
        expected = arguments(read_strings(MAIN / "res/values"))
        self.assertTrue(expected)
        for language, directory in LOCALES.items():
            with self.subTest(language=language):
                actual = arguments(read_strings(MAIN / "res" / directory))
                self.assertEqual(set(expected), set(actual))
                for key, values in expected.items():
                    self.assertEqual(values, actual[key], key)

    def test_device_loss_instructions_name_the_actual_desktop_commands(self):
        for language, directory in LOCALES.items():
            with self.subTest(language=language):
                path = PROJECT.parent / "frontend/src/locales" / f"{language}.json"
                device = json.loads(path.read_text(encoding="utf-8"))["linkDevice"]
                steps = read_strings(MAIN / "res" / directory)["lost_device_steps"]
                for key in ("title", "rekey"):
                    self.assertIn(device[key], steps)

    def test_indexed_format_types_and_repetitions_are_significant(self):
        def text(body):
            return arguments({"prompt": body})

        self.assertEqual(text("%1$d %2$s"), text("%2$s %1$d"))
        self.assertNotEqual(text("%1$d"), text("%1$s"))
        self.assertNotEqual(text("%1$d"), text("%1$d %1$d"))
