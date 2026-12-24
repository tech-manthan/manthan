// Stand-in for sharp (see package.json). Fails loudly if anything ever tries to use it.
throw new Error('sharp is not installed in the website: the image service is passthrough');
