"""One-time conditional transfer and independent public verification of the signed r44 development build."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile

HOST = 'cowplay-dev.hellowood.dev'
VERSION = '0.0.2-r44'
PREVIOUS = '0.0.2-r43'
SOURCE = 'b18a84ce9d6c5d7d1b22dc7878f0bd9329f3b81a'
RUN = 47460896305
ARTIFACT = 15906299466
ARTIFACT_DIGEST = '4257894548ff9ea1599c79860e769fafdec8cb2945de283555fb86186483ef5c'


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def write_json(file, value):
    file.write_text(json.dumps(value, indent=2, sort_keys=True) + '\n')


def artifacts_from_github(api, bundle):
    endpoint = 'repos/helloworlde/cowplay/actions'
    result = subprocess.check_output(['gh', 'api', f'{endpoint}/runs/{RUN}/artifacts'])
    artifacts = json.loads(result)['artifacts']
    matches = [a for a in artifacts if a['id'] == ARTIFACT and a['name'] == 'cowplay-signed-r2']
    require(len(matches) == 1, 'Original r44 release artifact missing')
    asset = matches[0]
    require(not asset['expired'] and asset['digest'] == 'sha256:' + ARTIFACT_DIGEST,
            'Unexpected r44 release artifact metadata')

    names = api['signed_names'](VERSION)[1] | {api['SUMS'], api['SUMS_SIGNATURE']}
    expected = {'latest.json'} | {f'assets/{name}' for name in names}
    with TemporaryDirectory(prefix='cowplay-r44-sealed-') as directory:
        archive = Path(directory) / 'release.zip'
        with archive.open('wb') as output:
            subprocess.run(['gh','api',f'{endpoint}/artifacts/{ARTIFACT}/zip'], stdout=output, check=True)
        with archive.open('rb') as handle:
            require(hashlib.file_digest(handle,'sha256').hexdigest() == ARTIFACT_DIGEST,
                    'Original signed artifact archive digest mismatch')
        with ZipFile(archive) as zip_file:
            require(sorted(zip_file.namelist()) == sorted(expected),'Unexpected signed archive members')
            (bundle / 'assets').mkdir(parents=True)
            for name in sorted(expected):
                (bundle / name).write_bytes(zip_file.read(name))
    print('Verified the original signed r44 release archive SHA-256 and exact membership')


def verify_bundle(api, key, bundle):
    latest = bundle / 'latest.json'
    assets = bundle / 'assets'
    catalog = api['read_catalog'](latest)
    require((catalog['version'],catalog['channel']) == (VERSION,'dev'),'Unexpected candidate version or channel')
    hashes = api['verify_assets'](assets,VERSION,key,api['read_checksums'](assets,VERSION,key))
    require(len(hashes) == 14,'Unexpected number of signed r44 attachments')
    api['verify_signature'](key,latest,assets / api['CATALOG_SIGNATURE'])
    require(hashes[api['MANIFEST']] == catalog['manifest_sha256'],'Catalog manifest digest mismatch')
    return latest, assets, hashes


def verified_previous(api, key, remote, work, *, require_etag):
    latest = work / 'previous.json'
    etag = remote.get(api['LATEST'],latest)
    old = api['read_catalog'](latest)
    require((old['version'],old['channel']) == (PREVIOUS,'dev'),'R2 predecessor is no longer r43 dev')
    if require_etag:
        require(re.fullmatch(r'"[0-9a-f]{32}"',etag or '') is not None,'Unexpected R2 predecessor ETag')
    signature_name = api['CATALOG_SIGNATURE']
    signature = work / 'previous.sig'
    remote.get(f"{api['asset_prefix'](PREVIOUS)}/{signature_name}",signature)
    api['verify_signature'](key,latest,signature)
    return api['digest'](latest), etag


def previous_record(api, key, origin, work, latest, hashes):
    previous_sha, etag = verified_previous(api,key,origin,work,require_etag=True)
    return {
        'host': HOST, 'version': VERSION, 'predecessor': PREVIOUS,
        'source_commit': SOURCE, 'signed_artifact_sha256': ARTIFACT_DIGEST,
        'previous_catalog_sha256': previous_sha, 'previous_catalog_etag': etag,
        'new_catalog_sha256': api['digest'](latest), 'attachments': hashes,
    }


def check_downloads(api, remote, work, hashes):
    prefix = api['asset_prefix'](VERSION)
    for name, expected in sorted(hashes.items()):
        api['verify_remote_file'](remote,f'{prefix}/{name}',work / 'object',expected)


def transfer_phase(api, key, args, work, latest, assets, hashes):
    require(api['configured_host']() == HOST,'Only the development mirror may be changed')
    origin = api['cloudflare_origin'](HOST,'dev')
    if args.phase == 'finalize':
        proof = json.loads(args.receipt.read_text())
        require(proof.get('public_verified') is True and proof.get('host') == HOST
                and proof.get('version') == VERSION and proof.get('source_commit') == SOURCE
                and proof.get('signed_artifact_sha256') == ARTIFACT_DIGEST
                and proof.get('new_catalog_sha256') == api['digest'](latest) and proof.get('attachments') == hashes,
                'Public proof does not match the sealed development release')
        current = work / 'current.json'
        origin.get(api['LATEST'],current)
        if current.read_bytes() == latest.read_bytes():
            check_downloads(api,origin,work,hashes)
            print('The exact signed r44 catalog is already active and all origin objects still match')
            return
    baseline = previous_record(api,key,origin,work,latest,hashes)
    prefix = api['asset_prefix'](VERSION)
    reply = work / 'response'
    if args.phase == 'stage':
        sums = api['SUMS']
        for name in [sums,*sorted(hashes.keys() - {sums})]:
            object_key = f'{prefix}/{name}'
            if not origin.put(object_key,assets / name,reply,('If-None-Match','*')):
                api['verify_remote_file'](origin,object_key,work / 'object',hashes[name])
        check_downloads(api,origin,work,hashes)
        require(previous_record(api,key,origin,work,latest,hashes) == baseline,
                'Update catalog changed while the immutable objects were staged')
        write_json(args.receipt,baseline)
        print('R2 origin has all 14 signed r44 objects; r43 is still the live catalog')
        return

    require(proof == {**baseline,'public_verified':True},
            'Public verification does not match the current predecessor and the sealed r44 bundle')
    check_downloads(api,origin,work,hashes)
    require(origin.put(api['LATEST'],latest,reply,('If-Match',baseline['previous_catalog_etag'])),
            'R2 catalog changed after the public verification; no pointer update was made')
    api['verify_remote_file'](origin,api['LATEST'],work / 'written-latest.json',baseline['new_catalog_sha256'])
    print('Conditionally switched the dev catalog from verified r43 to the signed r44; R2 origin read-back matches')


def public_phase(api, key, args, work, latest, hashes):
    record = json.loads(args.receipt.read_text())
    require(record['host'] == HOST and record['version'] == VERSION and record['predecessor'] == PREVIOUS
            and record['source_commit'] == SOURCE and record['signed_artifact_sha256'] == ARTIFACT_DIGEST
            and record['new_catalog_sha256'] == api['digest'](latest) and record['attachments'] == hashes,
            'Stage receipt does not match the signed development release')
    public = api['Remote'](api['public_origin'](HOST))
    prior, _ = verified_previous(api,key,public,work,require_etag=False)
    require(prior == record['previous_catalog_sha256'],'Public r43 predecessor differs from the origin')
    check_downloads(api,public,work,hashes)
    write_json(args.proof,{**record,'public_verified':True})
    print('Anonymous public HTTPS returned all 14 signed r44 attachments and the matching r43 predecessor')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('phase',choices=['fetch','stage','public','finalize'])
    parser.add_argument('--repo',type=Path,required=True)
    parser.add_argument('--bundle',type=Path,required=True)
    parser.add_argument('--receipt',type=Path)
    parser.add_argument('--proof',type=Path)
    args = parser.parse_args()
    api = runpy.run_path(str(args.repo.resolve() / 'scripts/cowplay-r2.py'))
    key = args.repo.resolve() / 'packaging/release-key.pem'
    if args.phase == 'fetch':
        artifacts_from_github(api,args.bundle)
        verify_bundle(api,key,args.bundle)
        return
    require(args.receipt is not None,'Path to the staging receipt or public proof is required')
    latest,assets,hashes = verify_bundle(api,key,args.bundle)
    with TemporaryDirectory(prefix='cowplay-r44-transfer-') as directory:
        work = Path(directory)
        if args.phase == 'public':
            require(args.proof is not None,'Public verification output path is required')
            public_phase(api,key,args,work,latest,hashes)
        else:
            transfer_phase(api,key,args,work,latest,assets,hashes)


if __name__ == '__main__':
    main()
