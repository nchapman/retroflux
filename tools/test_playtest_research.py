"""Offline concurrency checks for metered guide research."""

import multiprocessing
from pathlib import Path
from tempfile import TemporaryDirectory
import threading
import unittest
from unittest.mock import patch

from playtest_research import get_guide
from test_playtest_campaign import response


def lookup(cache, key):
    return get_guide(cache, 'Example', 'nes', True, key)


def fake_research(start, duplicate):
    def fetch(request, key):
        if key == 'first':
            start.set()
            duplicate.wait(.25)
        else:
            duplicate.set()
        return response()

    return patch('playtest_research.fetch', fetch)


def contender(cache, ready, start, duplicate, results):
    with fake_research(start, duplicate):
        ready.set()
        if start.wait(5):
            results.put(lookup(cache, 'second'))


class ResearchLockTests(unittest.TestCase):
    def test_concurrent_misses_pay_once(self):
        ctx = multiprocessing.get_context('spawn')
        for worker in (threading.Thread, ctx.Process):
            with self.subTest(worker=worker), TemporaryDirectory() as tmp:
                cache = Path(tmp)
                ready, start, duplicate = ctx.Event(), ctx.Event(), ctx.Event()
                results = ctx.Queue()

                with fake_research(start, duplicate):
                    other = worker(target=contender, args=(cache, ready, start, duplicate, results))
                    other.start()
                    self.assertTrue(ready.wait(5))
                    entry, cached = lookup(cache, 'first')
                    self.assertFalse(cached)
                    result = results.get(timeout=5)
                    other.join(5)
                    self.assertFalse(other.is_alive())
                    self.assertFalse(duplicate.is_set())
                    self.assertEqual(result, (entry, True))
