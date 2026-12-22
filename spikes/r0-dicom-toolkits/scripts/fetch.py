# Downloads the four IDC CT series (CC BY 4.0) into the current directory, one folder per series.
import sys, urllib.request, xml.etree.ElementTree as ET, os, concurrent.futures as cf
S={'explicit':'fa7bc19c-888d-4a19-8726-a20e44324a23','implicit':'bbe49be1-458a-48a1-bdce-6bd0d9f8bd53','jpeg-lossless':'9a214e6a-3c29-459a-9e2e-201ca592ed8c','jpeg-extended':'55a1d9a2-3514-44f4-bc66-0d7f36cbc53f'}
ns={'s':'http://s3.amazonaws.com/doc/2006-03-01/'}
for name,u in S.items():
    os.makedirs(name,exist_ok=True)
    x=urllib.request.urlopen(f'https://idc-open-data.s3.amazonaws.com/?list-type=2&prefix={u}/&max-keys=1000').read()
    keys=[k.text for k in ET.fromstring(x).findall('.//s:Key',ns)]
    def get(k):
        p=os.path.join(name,os.path.basename(k))
        if not os.path.exists(p): urllib.request.urlretrieve('https://idc-open-data.s3.amazonaws.com/'+k,p)
    with cf.ThreadPoolExecutor(8) as ex: list(ex.map(get,keys))
    print(name,len(keys))
