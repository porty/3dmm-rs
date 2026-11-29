Data files served with the 3dmm-rs web apps
===========================================

content/    The original 3D Movie Maker content files (*.3cn, *.3th), from
            3DMMForever (https://github.com/foone/3DMMForever), commit
            0dc9f73f0ef6ce94babb5fe359ab01f8fdd9fd6a, folder content-files/.
            3DMMForever continues Microsoft's open source release of 3D Movie Maker.
            License: MIT (Copyright (c) Microsoft Corporation), content/LICENSE.txt.

samples/    The 16 sample movies of the 3D Movie Maker CD (cd3/SAMPLES), from
            https://github.com/microsoft/Microsoft-3D-Movie-Maker, commit
            104b2653e68046c2f6373186169f281006db35b1.
            License: MIT (Copyright (c) Microsoft Corporation), samples/LICENSE.txt.

soundfont/  GeneralUser GS v2.0.3, a General MIDI SoundFont by S. Christian Collins,
            from https://github.com/mrbumpy409/GeneralUser-GS, commit
            97049183643d5fc5a9322a69c5b09efb667c6c3a (SHA-256 of the .sf2:
            9575028c7a1f589f5770fccc8cff2734566af40cd26ed836944e9a5152688cfe).
            License: soundfont/LICENSE.txt. https://www.schristiancollins.com

Each folder's files.tsv lists its files, sizes and SHA-256 hashes; the apps read
it and check what they download against it.
The same commits are used by the project's CI (.github/actions/content) and
scripts/get-soundfont.sh.

3dmm-rs itself: https://github.com/porty/3dmm-rs (MIT).
