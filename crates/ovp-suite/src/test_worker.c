// Test the process boundary as well as the frame protocol.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <unistd.h>

int main(void) {
    char header[1024];
    if (!fgets(header, sizeof header, stdin)) return 2;
    if (access("/etc/passwd", R_OK) == 0) return 3;
#ifdef __APPLE__
    // macOS checks network-bind at bind(), not on descriptor allocation.
    int sock = socket(AF_INET, SOCK_STREAM, 0);
    if (sock >= 0) {
        struct sockaddr_in address = { .sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK) };
        if (bind(sock, (struct sockaddr *)&address, sizeof address) == 0) return 4;
        close(sock);
    }
#endif
    if (strstr(header, "\"op\":\"handshake\"")) {
        int configured = 0;
        for (;;) {
            char op[32];
            char *p = strstr(header, "\"op\":\""), *id = strstr(header, "\"id\":");
            if (!p || !id || sscanf(p+6, "%31[a-z]", op)!=1) return 6;
            size_t count = 0;
            if (!strcmp(op, "process")) {
                char *bytes = strstr(header, "\"bytes\":");
                if (!bytes || !configured) return 7;
                count = strtoul(bytes+8, NULL, 10);
            } else if (!strcmp(op,"configure")) {
                if (configured) return 8;
                configured = 1;
            } else if (!strcmp(op,"drain")) configured = 0;
            else if (!strcmp(op,"close") && configured) return 9;
            unsigned char *frame = malloc(count);
            if (count && (!frame || fread(frame,1,count,stdin)!=count)) return 10;
            printf("{\"id\":%lu,\"version\":3,\"op\":\"%s\",\"ok\":true,\"bytes\":%zu,"
                   "\"deterministic\":true,\"latency\":0,\"dependencies\":[0,0]}\n",
                   strtoul(id+5,NULL,10), op, count);
            if (count) fwrite(frame,1,count,stdout);
            free(frame);
            fflush(stdout);
            if (!strcmp(op,"close")) return 0;
            if (!fgets(header,sizeof header,stdin)) return 11;
        }
    }
    int byte, i = 0;
    int wide = strstr(header, "rgba16le-linear-rec709") != NULL;
    if (wide && !strstr(header, "\"version\":2")) return 5;
    while ((byte = getchar()) != EOF) {
        putchar((i++ / (wide ? 2 : 1)) % 4 == 3 ? byte : 255-byte);
    }
    return 0;
}
