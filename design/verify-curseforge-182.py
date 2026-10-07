"""Check the public gateway using IDs and hashes; never reads an API key."""
import hashlib
import json
from urllib.parse import urlencode
from urllib.request import Request, urlopen

ORIGIN = 'https://download.chillpaiper.ru/mirror/v1/curseforge/'
def fetch(path):
    request = Request(ORIGIN + path, headers={'User-Agent':'ChillLauncher/1.8.2'})
    with urlopen(request, timeout=60) as response:
        return response.read()
def api(path):
    return json.loads(fetch(path))

assert api('status')['available'] is True
for query, loader in [('JEI',1),('Cloth Config',4)]:
    projects = api('mods/search?' + urlencode({'classId':6,'gameVersion':'1.20.1','modLoaderType':loader,'searchFilter':query}))['data']
    assert projects and all(project['gameId'] == 432 for project in projects)
    checked = False
    for project in projects:
        if project.get('allowModDistribution') is False:
            continue
        files = api(f"mods/{project['id']}/files?gameVersion=1.20.1&modLoaderType={loader}")['data']
        file = next((file for file in files if file['isAvailable'] and 0 < file['fileLength'] <= 8*1024*1024
                     and file['fileName'].endswith('.jar') and any(h['algo']==1 for h in file['hashes'])),None)
        if file is None:
            continue
        assert not file.get('downloadUrl'), 'Gateway leaked upstream download URL'
        assert '1.20.1' in file['gameVersions']
        assert ('Forge' if loader==1 else 'Fabric') in file['gameVersions']
        exact = api(f"mods/{project['id']}/files/{file['id']}")['data']
        assert exact['id'] == file['id'] and exact['modId'] == project['id']
        required = [dep for dep in file.get('dependencies',[]) if dep['relationType']==3]
        for dependency in required:
            dependency_project = api(f"mods/{dependency['modId']}")['data']
            assert dependency_project['gameId'] == 432 and dependency_project.get('allowModDistribution') is not False
            dependency_files = api(f"mods/{dependency['modId']}/files?gameVersion=1.20.1&modLoaderType={loader}")['data']
            assert any(candidate['isAvailable'] and '1.20.1' in candidate['gameVersions']
                       and ('Forge' if loader==1 else 'Fabric') in candidate['gameVersions']
                       and any(hash['algo']==1 for hash in candidate['hashes']) for candidate in dependency_files)
        data = fetch(f"download/{project['id']}/{file['id']}")
        sha1 = next(h['value'] for h in file['hashes'] if h['algo']==1)
        assert len(data)==file['fileLength'] and hashlib.sha1(data).hexdigest()==sha1.lower()
        assert data.startswith(b'PK'), 'Mod is not a JAR/ZIP'
        print(f"{project['name']}: loader {loader}, Minecraft 1.20.1, {len(data)} bytes, SHA1 verified, {len(required)} required dependencies checked")
        checked = True
        break
    assert checked, 'No eligible test mod'
print('CurseForge public status, catalogs, file metadata, dependencies and downloads passed')
