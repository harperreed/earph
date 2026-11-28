// ABOUTME: Generate a signed-16 reference whose stereo pairs encode their absolute frame index.
// ABOUTME: Compare every float32 frame of the virtual return against independently decoded indices.
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int generate(FILE *out, FILE *header) {
    unsigned char h[44];
    if (fread(h, 1, sizeof(h), header) != sizeof(h) || fwrite(h, 1, sizeof(h), out) != sizeof(h)) return 1;
    int16_t pcm[2048];
    const unsigned frames = 122u * 60 * 48000;
    for (unsigned start = 0; start < frames; start += 1024) {
        unsigned count = frames - start < 1024 ? frames - start : 1024;
        for (unsigned i = 0; i < count; i++) {
            unsigned frame = start + i;
            pcm[2*i] = 1 + (frame & 1023u);
            pcm[2*i+1] = 1 + ((frame >> ((frame & 1) ? 20 : 10)) & 1023u);
        }
        if (fwrite(pcm, 4, count, out) != count) return 1;
    }
    return fclose(out) != 0;
}

static int check(FILE *in) {
    unsigned char h[44];
    if (fread(h, 1, 44, in) != 44 || memcmp(h, "RIFF", 4) || memcmp(h+8, "WAVEfmt ", 8) ||
        h[20] != 3 || h[22] != 2 || h[24] != 128 || h[25] != 187 || h[34] != 32 || memcmp(h+36, "data", 4))
        return 2;
    uint32_t bytes;
    memcpy(&bytes, h+40, 4);
    float block[8192];
    uint64_t total=0, first=0, last=0, signal=0, differing=0, first_diff=0, longest=0, okay_run=0, zeros=0;
    size_t count;
    while ((count=fread(block, 8, 4096, in)) > 0) {
        for (size_t i=0; i<count; i++,total++) {
            float l=block[2*i], r=block[2*i+1];
            if (l==0 && r==0) {
                if (signal) zeros++;
                continue;
            }
            if (!signal) first=total;
            if (zeros) {
                if (!differing) first_diff=total-zeros-first;
                differing+=zeros;
                zeros=0;
                okay_run=0;
            }
            uint64_t expected=total-first;
            // Recover the two digits sent in this frame; division separates the base-1024 positions.
            uint64_t high=expected/((expected % 2) ? 1048576 : 1024);
            if (l*32768 != (float)(1+expected%1024) || r*32768 != (float)(1+high%1024)) {
                if (!differing) first_diff=expected;
                differing++;
                okay_run=0;
            } else {
                okay_run++;
                if (okay_run>longest) longest=okay_run;
            }
            signal++;
            last=total;
        }
    }
    if (ferror(in) || total*8!=bytes) return 3;
    printf("{\"capture_frames\":%" PRIu64 ",\"leading_zero_frames\":%" PRIu64 ",\"trailing_zero_frames\":%" PRIu64
           ",\"signal_span_frames\":%" PRIu64 ",\"nonzero_frames\":%" PRIu64 ",\"differing_frames\":%" PRIu64
           ",\"first_differing_index\":%" PRIu64 ",\"longest_matching_run_frames\":%" PRIu64 "}\n",
           total,first,zeros,signal ? last-first+1 : 0,signal,differing,first_diff,longest);
    return signal && !differing ? 0 : 4;
}

int main(int argc, char **argv) {
    if (argc==4 && !strcmp(argv[1],"generate")) {
        FILE *header=fopen(argv[2],"rb"), *out=fopen(argv[3],"wbx");
        return header && out ? generate(out,header) : 1;
    }
    if (argc==3 && !strcmp(argv[1],"check")) {
        FILE *in=fopen(argv[2],"rb");
        return in ? check(in) : 1;
    }
    return 2;
}
