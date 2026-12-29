"""Build the deterministic Design reference pack. Input: the static extract_des.py JSON, never PML."""
import argparse
import hashlib
import json
from pathlib import Path
import re

FIELDS = {
    "TYPE OF OWNER":"owner_type","PURP":"purp","PURP OF STRU":"stru_purp",
    "PURP OF ZONE":"zone_purp","ICLASS":"iclass","ICLASS OF OWNER":"owner_iclass",
    "HASCLN OF PARENT UPANEL":"upanel_hascln","SPMTYP OF OWNER OF OWNER":"ancestor_spmtyp",
    "FCACWT OF OWNER OF OWNER":"ancestor_fcacwt","FAAAWT OF OWNER OF OWNER":"ancestor_faaawt",
    "TYPE OF OWNER OF BRAN":"bran_owner_type","FUNC OF CLGREF":"clgref_func",
    "PROP SUBT":"prop_subt","PROP TYPE":"prop_type","PROP DESC":"prop_desc",
    **{n:n.lower() for n in "DTETYP HULLDE HULLPR HLCOLO SPMVOI FEMCOL RSTYP".split()},
}
def predicate(expr):
    if not expr: return []
    if expr=="(match(PURP, 'HBLO') neq 0)":return [[["purp","contains","HBLO"]]]
    if expr=="(TYPE OF OWNER inset ('STRU','SUBS','FRMW','SBFR'))":
        return [[["owner_type","eq",t]] for t in ("STRU","SUBS","FRMW","SBFR")]
    # Disjunctive normal form. Do not remove parentheses until the two known
    # grouped predicates are accounted for. Reject new syntax on regeneration.
    if expr.startswith("((PROP TYPE"):
        assert expr=="((PROP TYPE eq 'PENI') or (PROP DESC eq 'PENI')) and TYPE OF OWNER of BRAN eq 'HVAC'"
        return [[["prop_"+k,"eq","PENI"],["bran_owner_type","eq","HVAC"]] for k in ("type","desc")]
    if expr.startswith("(PROP SUBT eq 'FIRE') and "):
        expr=expr.replace("(PROP SUBT eq 'FIRE')","PROP SUBT eq 'FIRE'")
    groups=[]
    for part in re.split(' or ',expr,flags=re.I):
        terms=[]
        for term in re.split(' and ',part,flags=re.I):
            m=re.fullmatch(r"([a-zA-Z ]+?) +(eq|equal|neq) +('(?:[^']*)'|\d+|true|false)",term.strip(),re.I)
            if not m:raise ValueError(term)
            left,op,target=m.groups()
            key=FIELDS[re.sub(' +',' ',left.upper()).removesuffix(' OF CE')]
            terms.append([key,'ne' if op.lower()=='neq' else 'eq',target.strip("'")])
        groups.append(terms)
    return groups
def build(data):
    rules=[]
    for i,r in enumerate(data['rules'],1):
        assert r['order']==i
        slug=re.sub(r'[^a-z0-9]+','_',r['name'].lower()).strip('_')
        rules.append(dict(id='des.'+slug,name=r['name'],types=r['types'],when=predicate(r['condition']),
                          colour=r['colour'].lower(),translucency=r['translucency'],edges=r['edges']))
    assert len(rules)==len({r['id'] for r in rules})==157
    assert len({t for r in rules for t in r['types']})==89
    assert sum(bool(r['when']) for r in rules)==105
    assert sum(r['translucency']>0 for r in rules)==36 and sum(r['edges'] for r in rules)==63
    assert sum(r['colour'].isdigit() for r in rules)==15
    return rules
if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source",type=Path)
    parser.add_argument("--check",action='store_true')
    args=parser.parse_args()
    src=args.source.read_bytes()
    if hashlib.sha256(src).hexdigest()!='0c79243c851c02d32b8fb711a245f207dcb396c42a411d0c126a4e95fe52b159':
        raise SystemExit("Unreviewed Design input; check version, mappings and rule order first.")
    rules=build(json.loads(src))
    data=('[\n'+',\n'.join('  '+json.dumps(r,ensure_ascii=False,separators=(',',':')) for r in rules)+'\n]\n').encode()
    path=Path(__file__).resolve().parents[1]/'crates/plant-ui/src/colours/design.json'
    if args.check:
        if path.read_bytes()!=data:raise SystemExit('stale Design pack')
    else:
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(data)
    print(len(rules),'Design rules',hashlib.sha256(data).hexdigest())
