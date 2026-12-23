"""Are the voice names easy to tell apart, by eye and by ear?  python names.py NAME...   prints every pair that is too close.

By eye: at least 3 letters differ and no two names start with the same three letters.
By ear (CMU pronouncing dictionary, stress ignored): at least 3 sounds differ, or 2 when both names have at most 3 sounds; no rhymes."""
import itertools, re, sys
import cmudict
_D = cmudict.dict()
EXTRA = {"teasel": "T IY Z AH L", "lichen": "L AY K AH N", "burdock": "B ER D AA K", "tansy": "T AE N Z IY", "ochre": "OW K ER", "umber": "AH M B ER", "atoll": "AE T AO L", "ibex": "AY B EH K S", "tabor": "T EY B ER", "catkin": "K AE T K IH N", "halcyon": "HH AE L S IY AH N", "kestrel": "K EH S T R AH L", "marmot": "M AA R M AH T", "toucan": "T UW K AE N",
         "satchel": "S AE CH AH L", "gimlet": "G IH M L AH T", "tamarack": "T AE M ER AE K", "ibis": "AY B AH S", "sextant": "S EH K S T AH N T", "dovetail": "D AH V T EY L", "gannet": "G AE N AH T"}
# Assistants, voices and characters sold by others, and very well-known brands or people with word names.
TAKEN = set("""alexa siri cortana bixby nova echo onyx alloy fable shimmer ash ballad coral sage verse marin cedar juniper maple cove ember breeze arbor sol spruce vale sky
puck charon kore fenrir aoede leda orus zephyr callirrhoe autonoe enceladus iapetus umbriel algieba despina erinome algenib rasalgethi laomedeia achernar alnilam schedar gacrux
pulcherrima achird zubenelgenubi vindemiatrix sadachbia sadaltager sulafat aria jenny guy davis jasper pepper otter kindle apple amazon target shell dove puma jaguar nike lotus oracle
azure bolt zoom slack discord notion figma krisp tinder bumble delta orange mango opal halo swift prince madonna rihanna adele drake usher pink sting bono cher shakira beyonce airy buttery mellow glassy rounded
rachel domi bella antoni elli josh arnold adam sam andrea blake butter darius deepak erick glenn""".split())


def sounds(name):
    n = name.lower(); p = EXTRA[n].split() if n in EXTRA else [re.sub(r"\d", "", s) for s in _D[n][0]] if n in _D else None
    return p


def rhyme(name):
    n = name.lower()
    if n in EXTRA or n not in _D: return None
    p = _D[n][0]; k = max((i for i, s in enumerate(p) if s[-1] == "1"), default=0)
    return " ".join(re.sub(r"\d", "", s) for s in p[k:])


def distance(a, b):
    d = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        p, d[0] = d[0], i
        for j, y in enumerate(b, 1): p, d[j] = d[j], min(d[j] + 1, d[j - 1] + 1, p + (x != y))
    return d[-1]


def clash(a, b):
    la, lb, pa, pb = a.lower(), b.lower(), sounds(a), sounds(b); why = []
    if la[:3] == lb[:3]: why.append("same start")
    if distance(la, lb) < 3: why.append("look alike")
    if pa and pb and distance(pa, pb) < (2 if max(len(pa), len(pb)) <= 3 else 3): why.append("sound alike")
    if rhyme(a) and rhyme(a) == rhyme(b): why.append("rhyme")
    return why


if __name__ == "__main__":
    N = sys.argv[1:]
    print("not in the dictionary:", [n for n in N if not sounds(n)], " taken:", [n for n in N if n.lower() in TAKEN], " repeats:", {n for n in N if N.count(n) > 1})
    for a, b in itertools.combinations(N, 2):
        if w := clash(a, b): print(a, b, w)
