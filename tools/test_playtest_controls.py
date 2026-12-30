"""Offline campaign guide, Lab input and player goal tests."""

import json
import unittest

from playtest_controls import controls, goal, guide_prompt, guide_schema, validate_guide


def guide(system="nes", actions=None):
    return {
        "game": "Example", "system": system, "start": "Choose one player.",
        "objective": "Reach the next platform.", "controls": ["b fires"],
        "basics": ["Move between platforms"], "tips": ["Avoid spikes"],
        "progress": ["Scrolling terrain"],
        "recommended_actions": ["right", "right+b!"] if actions is None else actions,
    }


class GuideTests(unittest.TestCase):
    def test_schema_and_required_fields(self):
        sample = guide()
        schema = json.loads(json.dumps(guide_schema()))
        self.assertEqual(set(schema["required"]), set(sample))
        self.assertFalse(schema["additionalProperties"])
        self.assertEqual(validate_guide(sample), sample)
        for field in sample:
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate_guide({k: v for k, v in sample.items() if k != field})
        for bad in (None, [], dict(sample, extra=True), dict(sample, system="other"),
                    dict(sample, tips="string"), dict(sample, progress=[False]),
                    dict(sample, basics=[" "]), dict(sample, start="a\0b"),
                    dict(sample, game="x" * 321), dict(sample, controls=["a"] * 9)):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                validate_guide(bad)

    def test_prompt_mappings_and_choices(self):
        for system, mapping, confirm, chord in (
            ("nes", "A=a", "a!", "right+a!+b"),
            ("gb", "A=a, B=b, Select=select", "a!", "right+b+a!"),
            ("gbc", "A=a, B=b, Select=select", "a!", "left+select!"),
            ("gba", "R=r", "a!", "up+r~"),
            ("snes", "X=x", "a!", "left+x+y!"),
            ("genesis", "A=y, B=b, C=a", "a!", "down+y!"),
            ("dc", "A=b, B=a, X=y, Y=x, L=l2, R=r2", "b!", "lx=-24000+r2"),
        ):
            with self.subTest(system=system):
                prompt = guide_prompt("Example", system)
                for term in (mapping, "Example", system, "recommended_actions", "30 or 60"):
                    self.assertIn(term, prompt)
                sample = guide(system, ["idle", "start!", confirm, "up", "down", chord])
                self.assertEqual(controls(sample, system), sample["recommended_actions"])
        with self.assertRaises(ValueError):
            guide_prompt("Example", "unknown")
        with self.assertRaises(ValueError):
            goal(guide(), "dc")

    def test_mvs_reserves_coin_and_start_without_allowing_coin_chords(self):
        sample = guide('ng', ['right+b', 'right+a!', 'right', 'x+y', 'left'])
        expected = ['idle', 'start!', 'b!', 'select!', 'right+b', 'right+a!', 'right', 'x+y']
        self.assertEqual(controls(sample, 'ng'), expected)
        validate_guide(guide('ng', expected))
        self.assertIn('A=b, B=a, C=y, D=x', guide_prompt('Example', 'ng'))
        for text in (guide_prompt('Example', 'ng'), goal(sample, 'ng')):
            self.assertIn('Neo Geo MVS', text)
            self.assertIn('select! inserts one coin', text)
            self.assertIn('PUSH P1 START', text)
        startup = guide_schema('ng')['properties']['startup_actions']
        self.assertEqual(startup['maxItems'], 4)
        self.assertEqual(startup['items']['enum'], ['left', 'right', 'up', 'down', 'a!', 'y!', 'x!'])
        for bad in ('select!+b', 'select', 'coin', 'l', 'r', 'p2:b', 'lx=1'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                validate_guide(guide('ng', ['right', bad]))

    def test_playstation_digital_pad_reserves_cross_and_can_add_circle(self):
        sample = dict(guide('psx', ['up+b!', 'up+y', 'l+r2', 'x+l2+r']), startup_actions=['a!'])
        self.assertEqual(controls(sample, 'psx'), ['idle', 'start!', 'b!', 'a!', *sample['recommended_actions']])
        prompt = guide_prompt('Example', 'psx')
        self.assertIn('Cross=b, Circle=a, Square=y, Triangle=x', prompt)
        self.assertIn('L1=l, R1=r, L2=l2, R2=r2, Select=select', prompt)
        self.assertIn('PlayStation P1 digital pad', goal(sample, 'psx'))
        for bad in ('l3', 'r3', 'lx=123', 'ry=1', 'cross', 'p2:a'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                validate_guide(guide('psx', ['up', bad]))

    def test_sega_two_button_pads_reserve_both_buttons_and_only_gg_start(self):
        for system in ("sms", "sg1000", "gg"):
            with self.subTest(system=system):
                boot = ["idle", "start!", "b!", "a!"] if system == "gg" else ["idle", "b!", "a!"]
                prompt = guide_prompt("Example", system)
                self.assertIn("1=b, 2=a", prompt)
                self.assertIn("Always available: " + ", ".join(boot), prompt)
                sample = guide(system, ["right+b!", "left+a!", "b+a!", "down", "up", "a~"])
                sample["startup_actions"] = ["right", "left"]
                expected = (boot + ["right", "left"] + sample["recommended_actions"])[:8]
                self.assertEqual(controls(sample, system), expected)
                self.assertEqual("start!" in prompt, system == "gg")
                self.assertEqual("start!" in goal(sample, system), system == "gg")
                options = guide_schema(system)["properties"]["startup_actions"]
                self.assertEqual(options["items"]["enum"], ["left", "right", "up", "down"])
                for bad in ("select!", "y", "1", "2", "start!+b"):
                    with self.assertRaises(ValueError):
                        validate_guide(guide(system, ["right", bad]))

    def test_console_pause_cannot_be_added_by_a_guide(self):
        for system in ("sms", "sg1000"):
            for bad in ("start", "start!", "start~", "pause"):
                with self.subTest(system=system, bad=bad), self.assertRaises(ValueError):
                    controls(guide(system, ["right", bad]), system)
        validate_guide(guide("gg", ["start!", "right"]))

    def test_invalid_choices_fail_even_beyond_lab_budget(self):
        for actions in ([], ["idle"], ["right", None], ["a", "a"], ["left+b", "b+left"],
                        ["idle", "start!", "up", "down", "left", "right", "b", "b!", "a"]):
            with self.subTest(actions=actions), self.assertRaises(ValueError):
                validate_guide(guide(actions=actions))
        for bad in ("--help", "", "a!!", "b\n", "a;ls", "a+", "idle+b", "start!+a", "a+a!",
                    "left+right!", "down~+up", "p2:a", "a*2>b", "x", "r2", "lx=1",
                    "up+left+select+a+b", "a" * 49):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                controls(guide(actions=["up", "down", "left", "right", "b", "b!", "a", bad]), "nes")

    def test_dreamcast_menu_hints_use_lab_not_physical_labels(self):
        for text in (guide_prompt('Example', 'dc'), goal(guide('dc'), 'dc')):
            self.assertIn('Dreamcast A (b!)', text)
            self.assertIn('Dreamcast B (a!)', text)

    def test_dc_stick_range_and_per_system_buttons(self):
        validate_guide(guide("dc", ["ly=-32768+lx=32767+l2", "y~"]))
        for system, bad in (("dc", "lx=-32769"), ("dc", "ly=32768"), ("dc", "rx=1"),
                            ("dc", "lx=0"), ("dc", "lx=1+lx=2"), ("dc", "l"),
                            ("gb", "r"), ("gbc", "x"), ("gba", "x"), ("genesis", "c"), ("snes", "l2")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                validate_guide(guide(system, ["right", bad]))

    def test_name_entry_directions_and_select_survive_the_eight_action_cap(self):
        sample = guide(actions=['idle', 'start!', 'a!', 'right+b!', 'left+b!', 'b!', 'right', 'left'])
        sample.update(start='Use select! to register, then the D-pad to enter a name.',
                      startup_actions=['select!', 'up', 'down', 'left', 'right'])
        expected = ['idle', 'start!', 'a!', 'select!', 'up', 'down', 'left', 'right']
        self.assertEqual(controls(sample, 'nes'), expected)
        self.assertIn('Available inputs: ' + ', '.join(expected), goal(sample, 'nes'))

    def test_startup_buttons_are_system_specific_and_leave_room_for_gameplay(self):
        sample = guide('genesis', ['right', 'right+y!'])
        sample['startup_actions'] = ['down', 'y!']
        self.assertEqual(controls(sample, 'genesis')[:7],
                         ['idle', 'start!', 'a!', 'down', 'y!', 'right', 'right+y!'])
        for invalid in (['select!'], ['left+right'], ['down', 'down'], 'down', ['c!'],
                        ['up', 'down', 'left', 'right', 'b!', 'y!']):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                validate_guide(dict(sample, startup_actions=invalid))

    def test_boot_slots_and_model_priority(self):
        actions = ["left", "right", "right+a!+b", "b~", "down", "up", "b", "left+b!"]
        self.assertEqual(controls(guide(actions=actions), "nes"), ["idle", "start!", "a!", *actions[:5]])
        choices = controls(guide(actions=["a!+right", "idle"]), "nes")
        self.assertIn("left", choices)
        self.assertIn("a!+right", choices)
        self.assertNotIn("right+a!", choices)
        self.assertLessEqual(len(choices), 8)

    def test_sparse_guides_keep_movement_and_offer_action_chords(self):
        choices = controls(guide(actions=["idle", "start!"]), "nes")
        self.assertEqual(choices, ["idle", "start!", "a!", "left", "right", "left+a!", "right+a!"])
        analog = controls(guide("dc", ["ly=-24000", "r2"]), "dc")
        self.assertIn("ly=-24000+b!", analog)
        self.assertNotIn("left", analog)
        validate_guide(guide("dc", analog))

    def test_goal_uses_guide_and_steers_away_from_menus(self):
        result = goal(guide(), "nes")
        for term in ("Example", "one player", "next platform", "b fires", "between platforms",
                     "Avoid spikes", "Scrolling terrain", "interactive gameplay", "stay alive",
                     "never pause", "not to win", "right+b!"):
            self.assertIn(term, result)


if __name__ == "__main__":
    unittest.main()
