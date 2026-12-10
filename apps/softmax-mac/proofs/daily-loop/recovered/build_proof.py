import pathlib,subprocess,sys
root=pathlib.Path.home()/'Library/Caches/hermes-coglet-fixtures/t_c40d19f98d954077-run16'
p=root/'proof-run17';p.mkdir(mode=0o700)
(p/'Sources/Proof').mkdir(parents=True)
(p/'Sources/Proof/main.swift').write_text(sys.stdin.read())
(p/'Package.swift').write_text('''// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "Proof", platforms: [.macOS(.v14)], dependencies: [.package(path:"../coglet/apps/softmax-mac/Runtime"), .package(path:"../coglet/sdk/surface-swift")], targets:[.executableTarget(name:"Proof",dependencies:[.product(name:"SoftmaxRuntime",package:"Runtime"),.product(name:"CogletSurface",package:"surface-swift"),.product(name:"CogletTypes",package:"surface-swift")])])
''')
log=open(p/'build.log','w')
r=subprocess.run(['xcrun','swift','build','-Xswiftc','-DCOGLET_RUNTIME_TEST_HOOKS','--package-path',str(p)],stdout=log,stderr=subprocess.STDOUT)
print('BUILD_EXIT',r.returncode)
print((p/'build.log').read_text()[-9000:]);sys.exit(r.returncode)
