// Stand-in for sharp (see package.json). Fails loudly if anything ever tries to use it.
throw new Error('sharp is not installed in the docs site: the image service is passthrough');
