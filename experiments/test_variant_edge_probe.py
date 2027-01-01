import unittest

import p45_simulation as simulation
import variant_edge_probe as probe


class VariantEdgeProbeTests(unittest.TestCase):
    def test_retained_failure_has_exact_pcm_and_truth(self):
        case, substitution = probe.make_probe()
        self.assertEqual(simulation.pcm_hash(case.local),
                         "0d09fecde6c94b05d601eb4043545a420c5735ea9061a822e11d5add0f417835")
        self.assertEqual([simulation.pcm_hash(r.samples) for r in case.references[0]], [
            "3598e0b585b4d71d5fa09eeee4541d5059b343031fc6b882f1e802688765850e",
            "c1c1ab0b149f11812c4303c2640b1f4c82a15025eaf8db13a0d9790a7f5eb86e"])
        self.assertEqual(substitution, [55600, 55680])
        self.assertEqual(case.sponsor, [[21440, 55600]])
        source = case.references[0][0].samples
        self.assertEqual(case.local[:55600], source[:55600])
        self.assertEqual(case.local[55680:], source[55680:])

    def test_failure_is_within_complete_analysis_and_centered_guard_windows(self):
        case, substitution = probe.make_probe()
        geometry = probe.geometry(case, substitution)
        self.assertEqual(geometry["lastFullInsideWindow"], [55168, 55680])
        self.assertEqual(geometry["guardWindowsCenteredOnSubstitution"],
                         [[55360, 55872], [55424, 55936]])
        self.assertTrue(geometry["insideAnalysisCoversSubstitution"])
        self.assertTrue(geometry["centeredGuardHasCompleteContext"])
        self.assertFalse(geometry["unsupportedEndpointBlindSpot"])


if __name__ == "__main__":
    unittest.main()
