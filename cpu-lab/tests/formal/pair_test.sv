// Reference accounts are one-hot debts. Opening an account creates one
// permission opportunity. Transfer turns that into one response debt, then
// one completion debt. Only a killed load may forgive a response/completion.
module Check(input clk, local_reset, enqueue, store, input [1:0] id, input [3:0] data,
    input grant, input [1:0] ticket, input flush, cmd_ready, rsp_valid,
    input [1:0] rsp_id, input [3:0] rsp_data, input wb_ready, ack_ready);
    reg rst = 1;
    always @(posedge clk) rst <= 0;
    wire ready, cmd_valid, write, rsp_ready, load_busy, store_busy;
    wire load_grant, store_grant, drained, wb, ack;
    wire [1:0] cmd_id, load_id, store_id;
    wire [3:0] cmd_data, value;
    EffectPair dut(.*);

    reg [1:0] waiting, offered, sent, returned;
    reg [1:0] lid, sid;
    reg [3:0] ldata, sdata, answer;
    reg killed;
    wire [1:0] owned = waiting | offered | sent | returned;
    wire stop = flush || local_reset;
    wire distinct_id = !(owned[0] && lid == id || owned[1] && sid == id);
    wire admit = !stop && !owned[store] && distinct_id;
    wire [1:0] opened = (admit && enqueue) ? (store ? 2'b10 : 2'b01) : 0;
    wire [1:0] permission = (!stop && !offered && grant)
        ? (waiting & {ticket == sid, ticket == lid}) : 0;
    wire [1:0] pending = offered | permission;
    wire [1:0] issued = cmd_ready ? pending : 0;
    wire [1:0] matching = (sent | issued) & {rsp_id == sid, rsp_id == lid};
    wire [1:0] reply = rsp_valid ? matching : 0;
    wire dead = stop || killed;
    wire [1:0] cleared = {ack_ready, dead || wb_ready};

    always @(posedge clk) begin
        if (rst) begin
            waiting <= 0;
            offered <= 0;
            sent <= 0;
            returned <= 0;
            killed <= 0;
        end else begin
            waiting <= opened | (stop ? 2'b00 : waiting & ~permission);
            offered <= pending & ~issued;
            sent <= (sent | issued) & ~reply;
            returned <= (returned & ~cleared) | (reply & {1'b1, !dead});
            killed <= dead && (pending[0] || sent[0]) && !reply[0];
            if (opened[0]) begin lid <= id; ldata <= data; end
            if (opened[1]) begin sid <= id; sdata <= data; end
            if (reply[0]) answer <= rsp_data;

            assert({store_busy,load_busy} == owned);
            assert(ready == admit);
            if (load_busy) assert(load_id == lid);
            if (store_busy) assert(store_id == sid);
            if (store_busy && load_busy) assert(load_id != store_id);
            assert({store_grant,load_grant} == permission);
            assert(pending != 2'b11);
            assert(cmd_valid == (|pending));
            if (cmd_valid) begin
                assert(write == pending[1]);
                assert(cmd_id == (write ? sid : lid));
                assert(cmd_data == (write ? sdata : ldata));
            end
            assert(matching != 2'b11);
            assert(rsp_ready == (|matching));
            assert(drained == (reply[0] && dead));
            assert(wb == (returned[0] && !dead));
            if (wb) assert(value == answer);
            assert(ack == returned[1]);
        end
    end

    // Conditional progress lemma at *any* reachable occupancy. Three cycles
    // without new requests: squash and serve load, serve store, collect ACK.
    // No constraint on the environment in any other history.
    reg [1:0] service;
    wire answer_load = !(sent[0] || issued[0]) || reply[0];
    wire answer_store = !(sent[1] || issued[1]) || reply[1];
    wire quiet = !enqueue && cmd_ready && wb_ready && ack_ready;
    always @(posedge clk) begin
        if (rst) service <= 0;
        else begin
            service[0] <= quiet && stop && answer_load;
            service[1] <= service[0] && quiet &&
                answer_store;
            if (service[1] && quiet) begin
                assert(!load_busy && (!store_busy || ack));
                assert(!cmd_valid);
            end
            if (!$past(rst) && $past(service[1] && quiet))
                assert(!load_busy && !store_busy);
        end
    end

    // Non-destructive recovery with both sinks enabled. Release any locked
    // command, service each ID once, then accept the final result. Inputs are
    // conditional observations, never assumptions hiding other executions.
    reg [3:0] finish;
    reg [3:0] both;
    wire run = quiet && !stop;
    wire load_service = (!waiting[0] || permission[0]) && answer_load;
    wire store_service = (!waiting[1] || permission[1]) && answer_store;
`ifdef LEGAL_HOST
    // No duplicate responses or repeated grants in the coverage corpus.
    always @(posedge clk) if (!rst) begin
        assume(!grant || (|permission));
        assume(!rsp_valid || (|reply));
    end
`endif
    always @(posedge clk) begin
        if (rst) begin
            finish <= 0;
            both <= 0;
        end else begin
            finish[0] <= run;
            finish[1] <= run && finish[0] && load_service;
            finish[2] <= run && finish[1] && store_service;
            finish[3] <= run && finish[2];
            if (finish[3]) assert(!load_busy && !store_busy);
            both <= {both[2:0], waiting == 2'b11};
            cover(both[3] && finish[3] && !load_busy && !store_busy);
        end
    end

    // Keep a squashed read alive across four alternating generations of
    // the other slot. A delayed reply must still drain under its original ID.
    reg [2:0] reuse;
    always @(posedge clk) begin
        if (rst || !killed) reuse <= 0;
        else if (ack && ack_ready && store_id == {1'b1,reuse[0]} && reuse < 4) reuse <= reuse + 1;
        if (!rst) begin
            cover(reuse == 4 && killed && drained);
            cover(killed && !store_busy && enqueue && store && !stop && id == load_id && !ready);
            cover(store_grant && cmd_ready && rsp_valid && rsp_ready && rsp_id == store_id);
            cover(ack && wb);
            cover(flush && offered[1] && cmd_ready);
            cover(store_busy && service[0] && ack && !load_busy);
        end
    end
endmodule
