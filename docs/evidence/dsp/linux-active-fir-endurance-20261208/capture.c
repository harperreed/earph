// ABOUTME: Pace a private FIFO at 48 kHz and verify its first two hours of stereo PCM.
// ABOUTME: Compute each expected sample from the source WAV and the independently parsed correction.
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <openssl/evp.h>

enum { RATE=48000, GROUP=480, CHANNELS=2, FIR=4096, LATENCY=256, RING=8192 };
static int16_t history[RING][CHANNELS];
static void fail(const char *msg) { fprintf(stderr, "%s\n",msg); exit(1); }
static int64_t now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC,&t)) fail("no monotonic clock");
    return (int64_t)t.tv_sec*1000000000+t.tv_nsec;
}
static void wait_until(int64_t ns) {
    struct timespec t={ns/1000000000,ns%1000000000};
    int e; do { e=clock_nanosleep(CLOCK_MONOTONIC,TIMER_ABSTIME,&t,NULL); } while(e==EINTR);
    if(e) fail("pacing clock failed");
}
static void finish(FILE *out, uint64_t frame, int64_t begin, int64_t elapsed, int64_t max_late,
                   uint64_t nonzero, EVP_MD_CTX *hash) {
    unsigned char digest[EVP_MAX_MD_SIZE]; unsigned int n;
    if(!EVP_DigestFinal_ex(hash,digest,&n)) fail("SHA-256 finalization failed");
    fprintf(out,"{\"frames\":%"PRIu64",\"samples\":%"PRIu64",\"nonzero_samples\":%"PRIu64
            ",\"first_group_monotonic_ns\":%"PRId64",\"elapsed_ns\":%"PRId64
            ",\"max_reader_late_ns\":%"PRId64",\"different_samples\":0,\"capture_sha256\":\"",
            frame,frame*2,nonzero,begin,elapsed,max_late);
    for(unsigned i=0;i<n;i++) fprintf(out,"%02x",digest[i]);
    fprintf(out,"\"}\n");
}
int main(int argc,char **argv) {
    if(argc!=5) fail("usage: capture SECONDS SOURCE.wav FIR.wav FIFO");
    long seconds=strtol(argv[1],NULL,10);
    if(seconds<1 || seconds>7200) fail("invalid duration");
    uint64_t target=(uint64_t)seconds*RATE;
    FILE *source=fopen(argv[2],"rb"), *filter=fopen(argv[3],"rb");
    if(!source || !filter || fseek(source,44,SEEK_SET) || fseek(filter,44,SEEK_SET)) fail("WAV unavailable");
    struct {double left,right;} taps[FIR];
    if(fread(taps,sizeof(*taps),FIR,filter)!=FIR || fgetc(filter)!=EOF) fail("invalid FIR length");
    for(int i=0;i<FIR;i++) {
        double expected=i==0 ? 0.5 : (i==FIR-1 ? 0.25 : 0.0);
        if(taps[i].left!=expected || taps[i].right!=expected) fail("unexpected coefficient");
    }
    fclose(filter);
    FILE *fifo=fopen(argv[4],"rb");
    if(!fifo) fail("FIFO unavailable");
    EVP_MD_CTX *hash=EVP_MD_CTX_new();
    if(!hash || !EVP_DigestInit_ex(hash,EVP_sha256(),NULL)) fail("SHA-256 unavailable");
    int16_t samples[GROUP][2],inputs[GROUP][2];
    int64_t begin=0,max_late=0;
    uint64_t frame=0,nonzero=0;
    while(frame<target) {
        if(fread(samples,sizeof(*samples),GROUP,fifo)!=GROUP) fail("early capture EOF");
        if(fread(inputs,sizeof(*inputs),GROUP,source)!=GROUP) fail("early source EOF");
        if(!begin) begin=now();
        int64_t due=begin+(int64_t)(frame+GROUP)*1000000000/RATE;
        wait_until(due);
        int64_t end=now();
        if(end-due>max_late) max_late=end-due;
        for(int i=0;i<GROUP;i++) {
            int64_t p=(int64_t)frame+i;
            int64_t first=p-LATENCY,last=first-FIR+1;
            memcpy(history[p%RING],inputs[i],sizeof(inputs[i]));
            for(int ch=0;ch<2;ch++) {
                int a=first>=0 ? history[first%RING][ch] : 0;
                int b=last>=0 ? history[last%RING][ch] : 0;
                int expected=a/2+b/4;
                if((a%4)||(b%4)) fail("input divisibility assumption failed");
                if(samples[i][ch]!=expected) {
                    fprintf(stderr,"mismatch frame=%"PRId64" channel=%d expected=%d observed=%d\n",
                            p,ch,expected,samples[i][ch]);
                    return 2;
                }
                nonzero+=samples[i][ch]!=0;
            }
        }
        if(!EVP_DigestUpdate(hash,samples,sizeof(samples))) fail("SHA-256 update failed");
        frame+=GROUP;
        if(frame%(RATE*30)==0 || frame==target) {
            printf("{\"frames\":%"PRIu64",\"elapsed_ns\":%"PRId64",\"max_reader_late_ns\":%"PRId64"}\n",
                   frame,end-begin,max_late);
            fflush(stdout);
        }
    }
    FILE *done=fopen("capture.pending","wx");
    if(!done) fail("cannot open capture result");
    finish(done,frame,begin,now()-begin,max_late,nonzero,hash);
    if(fclose(done) || rename("capture.pending","capture.json")) fail("cannot publish capture result");
    EVP_MD_CTX_free(hash);
    fclose(source);
    // Continue at the same pace until the owner closes its output after the controller's final cut.
    while(fread(samples,sizeof(*samples),GROUP,fifo)==GROUP) {
        frame+=GROUP;
        wait_until(begin+(int64_t)frame*1000000000/RATE);
    }
    return ferror(fifo) ? 1 : 0;
}
