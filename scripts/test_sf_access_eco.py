"""Synthetic tests for a mirrored cell pin and two coincident via checks."""
import unittest
from sf_signoff.access_eco import match


class PinLanding(unittest.TestCase):
    def setUp(self):
        self.tech=dict(masters={'FF':dict(pins={'Q':dict(pin=[40,60],level=1)})},
                       grid=2,height=200,cuts=[20],vias=[[4,0]],dbu_per_micron=1000)
        self.plan=dict(master='FF',pin='Q',before=[40,60],after=[40,96],expected_sites=2,
                       enclosure_rule='ENC',rules={'ENC':2,'END':2})
        self.build=dict(dbu_per_micron=1000,instances=[],wires=[])
        self.markers=[]
        for x,y,o in [(0,60,'N'),(100,140,'FS')]:
            self.build['instances'].append(dict(name='I'+o,master='FF',role='active',x=x,y=0,width=100,height=200,orient=o))
            box=[x+30,y-10,x+50,y+10]
            self.build['wires'].append(dict(net='q'+o,rect=box,layer=[4,0],kind='via'))
            self.markers.extend([dict(kind='polygon',rule='ENC',bbox_dbu=[n*10 for n in box]),
                                 dict(kind='polygon',rule='END',bbox_dbu=[(x+30)*10,(y-10)*10,(x+37)*10,y*10])])

    def find(self):
        return match(self.build,self.tech,self.plan,10000,self.markers)

    def test_mirrored_master_and_units(self):
        self.assertEqual([s['net'] for s in self.find()],['qN','qFS'])
        self.assertEqual(self.tech['masters']['FF']['pins']['Q']['pin'],[40,60])
        self.assertRaises(ValueError,match,self.build,self.tech,self.plan,1000,self.markers)

    def test_missing_instance_and_unknown_rule(self):
        self.build['wires'][1]['layer']=[3,0]
        self.assertRaises(ValueError,self.find)
        self.build['wires'][1]['layer']=[4,0]
        self.markers[1]['rule']='OTHER'
        self.assertRaises(ValueError,self.find)

    def test_overlapping_duplicate_or_partial_marker(self):
        self.markers[3]=self.markers[1]
        self.assertRaises(ValueError,self.find)
        self.markers.pop()
        self.assertRaises(ValueError,self.find)

    def test_wrong_access_point_and_off_grid(self):
        for pos in ([42,96],[40,97],[40,200],[40,60],[40,True]):
            self.plan['after']=pos
            self.assertRaises(ValueError,self.find)
        self.plan['before']=[40,62]
        self.plan['after']=[40,96]
        self.assertRaises(ValueError,self.find)
