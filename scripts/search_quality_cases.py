"""Independent fixed-corpus wire and metric oracle; no DB or runtime access."""
from copy import deepcopy

LANES = ('baseline','tags','normalized')
TARGETS = {'q1':'d01@2','q2':'d01@2','q3':'d01@2','q4':'d01@2','q5':'d04@1'}
PATH_TARGETS = {'p1':'d01@2','p2':None}
# Authored 12 rows have one exact duplicate d01@2; versions are not inferred
# from search results or dynamically expanded from a reference engine.
PRIORITY = {'d01@2':1,'d02@1':0,'d03@1':0,'d04@1':0,'d05@1':0,
            'd06@1':0,'d07@1':0,'d08@1':0,'d09@1':1,'d10@1':0,'d11@1':0}
ORDER = tuple((lane,query,target) for lane in LANES for query,target in TARGETS.items()) + tuple(
    ('path',query,target) for query,target in PATH_TARGETS.items())


def require(condition,message):
    # Keep checks under Python -O as well as in ordinary interpreter mode.
    if not condition:
        raise AssertionError(message)


def exact(left,right):
    # Python dict equality alone accepts True == 1. The metric ABI distinguishes them.
    if type(left) is not type(right):
        return False
    if isinstance(left,dict):
        return left.keys()==right.keys() and all(exact(left[k],right[k]) for k in left)
    if isinstance(left,list):
        return len(left)==len(right) and all(exact(a,b) for a,b in zip(left,right))
    return left==right


def observed_metrics(wire: bytes) -> dict:
    require(type(wire) is bytes, 'wire must be exact bytes')
    try:
        lines=wire.decode('ascii').split('\n')
    except UnicodeDecodeError:
        raise AssertionError('wire is not ASCII') from None
    require(len(lines)==19 and lines[:2]==['search-quality/1','corpus\t12\t11'],
            'unexpected header, corpus size, result count or final newline')
    metrics={lane:{'hits':0,'total':5,'queries':[]} for lane in LANES}
    metrics['path']=[]
    for line,(lane,query,target) in zip(lines[2:],ORDER):
        fields=line.split('\t')
        require(len(fields)==4 and fields[:3]==['result',lane,query], 'unexpected lane/query order or fields')
        actual=[] if fields[3]=='-' else fields[3].split(',')
        require(len(actual)<=5 and len(actual)==len(set(actual)) and all(key in PRIORITY for key in actual),
                'unexpected rank ID, authored version, duplicate or top-five bound')
        ranks=[PRIORITY[key] for key in actual]
        require(ranks==sorted(ranks,reverse=True), 'priority ordering contradicted authored ranking keys')
        if lane=='path':
            hit=actual==([] if target is None else [target])
        else:
            hit=target in actual
        record={'id':query,'expected':target,'actual':actual,'hit':hit}
        if lane=='path':
            metrics['path'].append(record)
        else:
            metrics[lane]['queries'].append(record)
            metrics[lane]['hits']+=int(hit)
    return metrics


def check_reference(wire: bytes, metrics: dict) -> dict:
    observed=observed_metrics(wire)
    require(exact(observed,metrics), 'reported metric labels, actual results, hits or totals differ from wire')
    # Paths are exact authored lexical lookup, not retrieval quality hit-rate.
    # FTS lanes deliberately have no pass threshold: misses remain visible.
    require(all(row['hit'] for row in observed['path']), 'authored exact path lookup differs')
    return observed


def check_metric_oracle():
    # Authored arithmetic mocks only; these are not measured retrieval results.
    # Provide explicit booleans and hit totals, independently from the parser.
    fixture={
        'baseline':((['d01@2','d09@1'],True),(['d02@1'],False),(['d03@1'],False),
                    (['d01@2','d06@1'],True),(['d04@1','d07@1'],True)),
        'tags':((['d11@1'],False),([],False),(['d01@2'],True),(['d06@1'],False),(['d04@1'],True)),
        'normalized':((['d01@2'],True),(['d01@2','d02@1'],True),(['d01@2','d03@1'],True),
                      (['d01@2','d06@1'],True),(['d07@1'],False)),
    }
    counts={'baseline':3,'tags':2,'normalized':4}
    want={lane:{'hits':counts[lane],'total':5,'queries':[
        {'id':q,'expected':target,'actual':ids,'hit':hit}
        for ((q,target),(ids,hit)) in zip(TARGETS.items(),fixture[lane])]} for lane in LANES}
    want['path']=[{'id':'p1','expected':'d01@2','actual':['d01@2'],'hit':True},
                  {'id':'p2','expected':None,'actual':[],'hit':True}]
    lines=['search-quality/1','corpus\t12\t11']
    for lane in (*LANES,'path'):
        rows=want['path'] if lane=='path' else want[lane]['queries']
        lines.extend('result\t'+lane+'\t'+r['id']+'\t'+(','.join(r['actual']) or '-') for r in rows)
    wire='\n'.join(lines).encode('ascii')
    require(exact(check_reference(wire,want),want),'mock arithmetic differs')

    def must_reject(function):
        try:
            function()
        except AssertionError:
            return
        raise AssertionError('metric oracle accepted an ordinary malformed or false result')

    for field,value in (('hits',4),('total',4)):
        bad=deepcopy(want)
        bad['baseline'][field]=value
        must_reject(lambda: check_reference(wire,bad))
    for field,value in (('expected','d04@1'),('hit',False),('hit',1),('actual',['d09@1','d01@2'])):
        bad=deepcopy(want)
        bad['baseline']['queries'][0][field]=value
        must_reject(lambda: check_reference(wire,bad))
    bad=deepcopy(want)
    bad['path'][1]['hit']=False
    must_reject(lambda: check_reference(wire,bad))
    rank_row=b'result\tbaseline\tq1\td01@2,d09@1'
    for broken in (
        wire+b'\n', wire.rsplit(b'\n',1)[0], wire.replace(b'corpus\t12\t11',b'corpus\t12\t12',1),
        wire.replace(b'result\tbaseline\tq1',b'result\tbaseline\tq2',1),
        wire.replace(rank_row,b'result\tbaseline\tq1\td01@2,d01@2',1),
        wire.replace(rank_row,b'result\tbaseline\tq1\td01@1',1),
        wire.replace(rank_row,b'result\tbaseline\tq1\td01@2,d09@1,d02@1,d03@1,d04@1,d05@1',1),
        wire.replace(b'result\tbaseline\tq4\td01@2,d06@1',b'result\tbaseline\tq4\td06@1,d01@2',1),
    ):
        must_reject(lambda: observed_metrics(broken))
    missed_path=wire.replace(b'result\tpath\tp1\td01@2',b'result\tpath\tp1\t-',1)
    measured=observed_metrics(missed_path)
    require(measured['path'][0]['hit'] is False,'path miss was hidden')
    must_reject(lambda: check_reference(missed_path,measured))
