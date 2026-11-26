// ABOUTME: Read card-bound ALSA control identities, raw values and advertised dB conversions.
// ABOUTME: Keep both handles open across removal to distinguish a retired device from its neighbor.
#include <alsa/asoundlib.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

struct card {
    snd_ctl_t *ctl;
    snd_ctl_elem_id_t *ids[32];
    unsigned int count;
};

static void check(int result, const char *operation) {
    if (result < 0) {
        fprintf(stderr, "%s: %s\n", operation, snd_strerror(result));
        exit(2);
    }
}

static void open_card(struct card *card, const char *device) {
    snd_ctl_elem_list_t *list;
    snd_ctl_elem_list_alloca(&list);
    check(snd_ctl_open(&card->ctl, device, SND_CTL_READONLY | SND_CTL_NONBLOCK), "open control");
    struct pollfd fd;
    if (snd_ctl_poll_descriptors(card->ctl, &fd, 1) != 1 ||
        (fcntl(fd.fd, F_GETFL) & O_ACCMODE) != O_RDONLY) {
        fprintf(stderr, "expected one read-only control descriptor\n");
        exit(2);
    }
    check(snd_ctl_elem_list(card->ctl, list), "count controls");
    unsigned int total = snd_ctl_elem_list_get_count(list);
    if (!total || total > 32) exit(2);
    check(snd_ctl_elem_list_alloc_space(list, total), "allocate control IDs");
    check(snd_ctl_elem_list(card->ctl, list), "list controls");
    card->count = snd_ctl_elem_list_get_used(list);
    if (card->count != total) exit(2);
    for (unsigned int i = 0; i < total; i++) {
        check(snd_ctl_elem_id_malloc(&card->ids[i]), "allocate ID");
        snd_ctl_elem_list_get_id(list, i, card->ids[i]);
    }
    snd_ctl_elem_list_free_space(list);
}

static void observe(struct card *card, const char *label, const char *phase, int removed) {
    snd_ctl_elem_info_t *info;
    snd_ctl_elem_value_t *value;
    snd_ctl_elem_info_alloca(&info);
    snd_ctl_elem_value_alloca(&value);
    for (unsigned int i = 0; i < card->count; i++) {
        snd_ctl_elem_id_t *id = card->ids[i];
        snd_ctl_elem_value_set_id(value, id);
        int result = snd_ctl_elem_read(card->ctl, value);
        printf("ELEMENT device=%s phase=%s numid=%u iface=%d index=%u device_no=%u subdevice=%u name=[%s] read=%d\n",
               label, phase, snd_ctl_elem_id_get_numid(id), snd_ctl_elem_id_get_interface(id),
               snd_ctl_elem_id_get_index(id), snd_ctl_elem_id_get_device(id),
               snd_ctl_elem_id_get_subdevice(id), snd_ctl_elem_id_get_name(id), result);
        if (removed) {
            if (result != -ENODEV) exit(3);
            continue;
        }
        check(result, "read element");
        snd_ctl_elem_info_set_id(info, id);
        check(snd_ctl_elem_info(card->ctl, info), "get element type");
        snd_ctl_elem_type_t type = snd_ctl_elem_info_get_type(info);
        unsigned int channels = snd_ctl_elem_info_get_count(info);
        if (type != SND_CTL_ELEM_TYPE_BOOLEAN && type != SND_CTL_ELEM_TYPE_INTEGER) continue;
        printf("TYPE device=%s phase=%s numid=%u type=%s count=%u\n",
               label, phase, snd_ctl_elem_id_get_numid(id), snd_ctl_elem_type_name(type), channels);
        for (unsigned int ch = 0; ch < channels; ch++) {
            long raw = type == SND_CTL_ELEM_TYPE_BOOLEAN ? snd_ctl_elem_value_get_boolean(value, ch)
                                                        : snd_ctl_elem_value_get_integer(value, ch);
            printf("VALUE device=%s phase=%s numid=%u channel_index=%u raw=%ld",
                   label, phase, snd_ctl_elem_id_get_numid(id), ch, raw);
            if (type == SND_CTL_ELEM_TYPE_INTEGER) {
                long min, max, actual;
                printf(" raw_min=%ld raw_max=%ld", snd_ctl_elem_info_get_min(info), snd_ctl_elem_info_get_max(info));
                if (snd_ctl_get_dB_range(card->ctl, id, &min, &max) >= 0 &&
                    snd_ctl_convert_to_dB(card->ctl, id, raw, &actual) >= 0) {
                    printf(" centidB=%ld centidB_min=%ld centidB_max=%ld", actual, min, max);
                } else {
                    printf(" dB=unknown");
                }
            }
            putchar('\n');
        }
    }
}

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    struct card a = {0}, b = {0};
    open_card(&a, argv[1]);
    open_card(&b, argv[2]);
    observe(&a, "A", "before", 0);
    observe(&b, "B", "before", 0);
    puts("OBSERVE_UNPLUG_NOW");
    fflush(stdout);
    for (int i = 0; i < 500 && access(argv[3], F_OK) == 0; i++) usleep(20000);
    if (access(argv[3], F_OK) == 0 || errno != ENOENT) return 3;
    observe(&a, "A", "after", 1);
    observe(&b, "B", "after", 0);
    for (unsigned int i = 0; i < a.count; i++) snd_ctl_elem_id_free(a.ids[i]);
    for (unsigned int i = 0; i < b.count; i++) snd_ctl_elem_id_free(b.ids[i]);
    check(snd_ctl_close(a.ctl), "close selected control");
    check(snd_ctl_close(b.ctl), "close remaining control");
    puts("MIXER_READBACK_EXIT=0");
    return 0;
}
