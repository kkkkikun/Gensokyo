import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('submission_log', Path(__file__).parents[2] / 'scripts/analyze-submission-log.py')
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class ExternalTranscriptTests(unittest.TestCase):
    def test_default_signal_is_not_reported_as_normal_exit(self):
        data = module.inspect('Gensokyo: disk suite begin: /musl/basic/pipe\nGensokyo: disk suite result: /musl/basic/pipe: Signaled(13)\n')
        self.assertEqual(data['cases'][0]['observation'], 'signaled')

    def test_retained_heap_requires_complete_namespace_audit(self):
        active = 'Gensokyo: root namespace active: additive RAM, lower files readonly\n'
        case = ('Gensokyo: disk suite begin: /musl/basic/write\n'
                'Gensokyo: disk suite result: /musl/basic/write: exited=0\n'
                'Gensokyo: disk suite accounting: frames=1->1 live=0 heap=x->y\n')
        audit = 'Gensokyo: root namespace released: heap=base->base balanced=true\n'
        complete = module.inspect(active + case + audit)
        self.assertTrue(complete['namespace_heap_verified'])
        self.assertTrue(complete['cases'][0]['balanced_resources'])
        self.assertEqual(complete['cases'][0]['heap_scope'], 'namespace')
        truncated = module.inspect(active + case)
        self.assertFalse(truncated['namespace_heap_verified'])
        self.assertFalse(truncated['cases'][0]['balanced_resources'])
        self.assertIsNotNone(truncated['namespace_heap_error'])

    def test_boot_only_is_not_a_test_attempt(self):
        data = module.inspect('qemu-system-loongarch64 -smp 1\nGensokyo: boot plan not run: no user path\nGensokyo: boot ok\nGensokyo: shutdown\n')
        self.assertEqual(data['cases'], [])
        self.assertEqual(data['explicit_not_run'], ['no user path'])

    def test_exit_zero_stays_unjudged_and_leak_is_retained(self):
        data = module.inspect('qemu\nGensokyo: disk suite begin: /musl/basic/write\nGensokyo: disk suite result: /musl/basic/write: exited=0\nGensokyo: disk suite accounting: frames=1->0 live=0 heap=x->x\n')
        self.assertEqual(data['cases'][0]['observation'], 'exited_zero_unjudged')
        self.assertFalse(data['cases'][0]['balanced_resources'])

    def test_truncated_group_and_program_do_not_become_complete(self):
        data = module.inspect('qemu\n#### OS COMP TEST GROUP START basic-musl ####\nGensokyo: disk suite begin: /musl/basic/write\n')
        self.assertFalse(data['group_boundaries_complete'])
        self.assertFalse(data['kernel_boot_complete'])
        self.assertEqual(data['cases'][0]['observation'], 'incomplete')
