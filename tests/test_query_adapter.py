import sys
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"tools"))
from watch.planner import parse_request


class PlannerTests(unittest.TestCase):
    fields={"revenue":{"type":"decimal","unit":"USD"},"market":{"type":"string"},
            "active":{"type":"boolean"}}
    def test_bounded_template(self):
        result=parse_request('Find documents where revenue >= 100.25 USD AND market = "US" as of 2026-01-01',
                            "filing",1,self.fields)
        self.assertEqual(result["status"],"typed_plan")
        self.assertEqual(result["plan"]["as_of"],"2026-01-01")
        self.assertEqual(result["plan"]["predicates"][0],{"field":"revenue","op":"gte","value":"100.25","unit":"USD"})
    def test_uncertain_request_never_defaults_unit_or_date(self):
        for query in ['Find documents where revenue >= 100 as of 2026-01-01',
                      'Find documents where revenue >= 100 USD',
                      'Find documents where revenue >= 100 EUR as of 2026-01-01',
                      'Find documents where active = true OR active = false as of 2026-01-01',
                      'SELECT * FROM revisions','Find documents where revenue >= 1e3 USD as of 2026-01-01']:
            self.assertEqual(parse_request(query,"filing",1,self.fields)["status"],"clarification_required")
