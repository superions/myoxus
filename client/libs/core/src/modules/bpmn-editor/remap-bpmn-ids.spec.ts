// SPDX-License-Identifier: AGPL-3.0-or-later

import { inspectBpmnSource } from "@myoxus/bpmn-editor/source";
import { describe, expect, test } from "vitest";

import { remapBpmnTemplateIds } from "./remap-bpmn-ids";

const NCNAME_PATTERN = /^[A-Za-z_][A-Za-z0-9._-]*$/;

function collectDeclaredIds(xml: string): string[] {
  const ids: string[] = [];
  const tagPattern = /<(?![/!?])[^>]+>/g;
  const idAttrPattern = /\bid=(["'])([^"']+)\1/g;
  let tagMatch: RegExpExecArray | null;
  while ((tagMatch = tagPattern.exec(xml)) !== null) {
    const tag = tagMatch[0];
    idAttrPattern.lastIndex = 0;
    let attrMatch: RegExpExecArray | null;
    while ((attrMatch = idAttrPattern.exec(tag)) !== null) {
      ids.push(attrMatch[2]!);
    }
  }
  return ids;
}

const EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW = `<?xml version="1.0" encoding="UTF-8"?>
<definitions id="Defs_1" targetNamespace="urn:myoxus:bpmn:test"
  xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL"
  xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
  xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
  xmlns:di="http://www.omg.org/spec/DD/20100524/DI">
  <!-- Keep comment reference Task_Triage untouched -->
  <message id="Msg_Alert" name="Alert Message" />
  <error id="Err_Timeout" name="Timeout Error" errorCode="TIMEOUT" />
  <escalation id="Esc_Tier2" name="Tier 2 Escalation" escalationCode="T2" />
  <signal id="Sig_Done" name="Completion Signal" />
  <itemDefinition id="Item_Ticket" />
  <dataStore id="Store_Tickets" name="Ticket Store" itemSubjectRef="Item_Ticket" />
  <process id="Process_1" name="Task_Triage Escalation Flow" isExecutable="false">
    <laneSet id="LaneSet_1">
      <lane id="Lane_Ops" name="Operations">
        <flowNodeRef>Start_1</flowNodeRef>
        <flowNodeRef>Task_Triage</flowNodeRef>
        <flowNodeRef>Boundary_SLA</flowNodeRef>
        <flowNodeRef>Gateway_Decision</flowNodeRef>
        <flowNodeRef>Task_Resolve</flowNodeRef>
        <flowNodeRef>Task_Escalate</flowNodeRef>
        <flowNodeRef>End_Done</flowNodeRef>
      </lane>
    </laneSet>
    <startEvent id="Start_1" name="Start_1 received">
      <outgoing>Flow_1</outgoing>
    </startEvent>
    <userTask id="Task_Triage" name="Triage Task_Triage">
      <documentation>Do not corrupt Task_Triage in documentation text.</documentation>
      <incoming>Flow_1</incoming>
      <outgoing>Flow_2</outgoing>
    </userTask>
    <boundaryEvent id="Boundary_SLA" name="SLA breach" attachedToRef="Task_Triage" cancelActivity="true">
      <outgoing>Flow_Esc</outgoing>
      <escalationEventDefinition id="EscDef_1" escalationRef="Esc_Tier2" />
    </boundaryEvent>
    <exclusiveGateway id="Gateway_Decision" name="Approved?" default="Flow_Resolve">
      <incoming>Flow_2</incoming>
      <outgoing>Flow_Resolve</outgoing>
      <outgoing>Flow_Reject</outgoing>
    </exclusiveGateway>
    <serviceTask id="Task_Resolve" name="Resolve">
      <incoming>Flow_Resolve</incoming>
      <outgoing>Flow_Finish</outgoing>
    </serviceTask>
    <userTask id="Task_Escalate" name="Escalate">
      <incoming>Flow_Esc</incoming>
      <incoming>Flow_Reject</incoming>
      <outgoing>Flow_EscFinish</outgoing>
    </userTask>
    <endEvent id="End_Done" name="Completed">
      <incoming>Flow_Finish</incoming>
      <incoming>Flow_EscFinish</incoming>
      <signalEventDefinition id="SigDef_1" signalRef="Sig_Done" />
    </endEvent>
    <dataStoreReference id="DataStoreRef_1" name="Tickets" dataStoreRef="Store_Tickets" />
    <sequenceFlow id="Flow_1" sourceRef="Start_1" targetRef="Task_Triage" />
    <sequenceFlow id="Flow_2" sourceRef="Task_Triage" targetRef="Gateway_Decision" />
    <sequenceFlow id="Flow_Resolve" name="Yes" sourceRef="Gateway_Decision" targetRef="Task_Resolve" />
    <sequenceFlow id="Flow_Reject" name="No" sourceRef="Gateway_Decision" targetRef="Task_Escalate" />
    <sequenceFlow id="Flow_Esc" sourceRef="Boundary_SLA" targetRef="Task_Escalate" />
    <sequenceFlow id="Flow_Finish" sourceRef="Task_Resolve" targetRef="End_Done" />
    <sequenceFlow id="Flow_EscFinish" sourceRef="Task_Escalate" targetRef="End_Done" />
  </process>
  <bpmndi:BPMNDiagram id="Diagram_1">
    <bpmndi:BPMNPlane id="Plane_1" bpmnElement="Process_1">
      <bpmndi:BPMNShape id="Shape_Lane_Ops" bpmnElement="Lane_Ops" isHorizontal="true">
        <dc:Bounds x="40" y="40" width="900" height="360" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Start_1" bpmnElement="Start_1">
        <dc:Bounds x="100" y="140" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Task_Triage" bpmnElement="Task_Triage">
        <dc:Bounds x="200" y="118" width="120" height="80" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Boundary_SLA" bpmnElement="Boundary_SLA">
        <dc:Bounds x="242" y="180" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Gateway_Decision" bpmnElement="Gateway_Decision" isMarkerVisible="true">
        <dc:Bounds x="380" y="133" width="50" height="50" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Task_Resolve" bpmnElement="Task_Resolve">
        <dc:Bounds x="500" y="80" width="120" height="80" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_Task_Escalate" bpmnElement="Task_Escalate">
        <dc:Bounds x="500" y="220" width="120" height="80" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_End_Done" bpmnElement="End_Done">
        <dc:Bounds x="700" y="140" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="Shape_DataStoreRef_1" bpmnElement="DataStoreRef_1">
        <dc:Bounds x="200" y="280" width="50" height="50" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNEdge id="Edge_Flow_1" bpmnElement="Flow_1">
        <di:waypoint x="136" y="158" />
        <di:waypoint x="200" y="158" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_2" bpmnElement="Flow_2">
        <di:waypoint x="320" y="158" />
        <di:waypoint x="380" y="158" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Resolve" bpmnElement="Flow_Resolve">
        <di:waypoint x="430" y="158" />
        <di:waypoint x="500" y="120" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Reject" bpmnElement="Flow_Reject">
        <di:waypoint x="405" y="183" />
        <di:waypoint x="500" y="260" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Esc" bpmnElement="Flow_Esc">
        <di:waypoint x="260" y="216" />
        <di:waypoint x="500" y="260" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_Finish" bpmnElement="Flow_Finish">
        <di:waypoint x="620" y="120" />
        <di:waypoint x="700" y="158" />
      </bpmndi:BPMNEdge>
      <bpmndi:BPMNEdge id="Edge_Flow_EscFinish" bpmnElement="Flow_EscFinish">
        <di:waypoint x="620" y="260" />
        <di:waypoint x="700" y="158" />
      </bpmndi:BPMNEdge>
    </bpmndi:BPMNPlane>
  </bpmndi:BPMNDiagram>
</definitions>
`;

describe("remapBpmnTemplateIds", () => {
  test("produces accepted editable BPMN 2.0 XML with zero shared IDs across runs and intact references", () => {
    const baseline = inspectBpmnSource(
      EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW,
    );
    expect(baseline.status).toBe("accepted");

    const first = remapBpmnTemplateIds(
      EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW,
    );
    const second = remapBpmnTemplateIds(
      EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW,
    );

    const inspectedFirst = inspectBpmnSource(first);
    expect(inspectedFirst.status).toBe("accepted");
    if (inspectedFirst.status === "accepted") {
      expect(inspectedFirst.editability.state).toBe("editable");
    }

    const inspectedSecond = inspectBpmnSource(second);
    expect(inspectedSecond.status).toBe("accepted");
    if (inspectedSecond.status === "accepted") {
      expect(inspectedSecond.editability.state).toBe("editable");
    }

    const originalIds = new Set(
      collectDeclaredIds(EDITABLE_BPMN_WITH_LANES_BOUNDARY_AND_DEFAULT_FLOW),
    );
    const firstIds = collectDeclaredIds(first);
    const secondIds = collectDeclaredIds(second);

    expect(firstIds.length).toBe(originalIds.size);
    expect(secondIds.length).toBe(originalIds.size);
    expect(new Set(firstIds).size).toBe(firstIds.length);
    expect(new Set(secondIds).size).toBe(secondIds.length);

    for (const id of firstIds) {
      expect(id).toMatch(NCNAME_PATTERN);
      expect(originalIds.has(id)).toBe(false);
    }
    const firstIdSet = new Set(firstIds);
    for (const id of secondIds) {
      expect(id).toMatch(NCNAME_PATTERN);
      expect(originalIds.has(id)).toBe(false);
      expect(firstIdSet.has(id)).toBe(false);
    }

    // Labels, documentation text, and XML comments remain uncorrupted.
    expect(first).toContain('name="Task_Triage Escalation Flow"');
    expect(first).toContain('name="Start_1 received"');
    expect(first).toContain('name="Triage Task_Triage"');
    expect(first).toContain(
      "<documentation>Do not corrupt Task_Triage in documentation text.</documentation>",
    );
    expect(first).toContain(
      "<!-- Keep comment reference Task_Triage untouched -->",
    );

    // Reference attributes and text elements all resolve to newly generated IDs.
    for (const refMatch of first.matchAll(
      /\b(?:bpmnElement|sourceRef|targetRef|attachedToRef|default|dataStoreRef|itemSubjectRef|escalationRef|signalRef)="([^"]+)"/g,
    )) {
      expect(firstIdSet.has(refMatch[1]!)).toBe(true);
    }
    for (const textRefMatch of first.matchAll(
      /<(?:flowNodeRef|incoming|outgoing)>([^<]+)<\/(?:flowNodeRef|incoming|outgoing)>/g,
    )) {
      expect(firstIdSet.has(textRefMatch[1]!.trim())).toBe(true);
    }
  });

  test("remaps processRef, messageRef, errorRef, data association sourceRef/targetRef elements, and local QNames without touching foreign QNames", () => {
    const xml = `<?xml version="1.0" encoding="UTF-8"?>
<b:definitions id="Def_Collab" targetNamespace="urn:local:ns"
  xmlns:b="http://www.omg.org/spec/BPMN/20100524/MODEL"
  xmlns:tns="urn:local:ns"
  xmlns:foreign="urn:external:ns">
  <b:message id="Msg_Local" name="Local" />
  <b:error id="Err_Local" name="Error" />
  <b:collaboration id="Collab_1">
    <b:participant id="Part_1" name="Pool" processRef="Proc_1" />
  </b:collaboration>
  <b:process id="Proc_1">
    <b:laneSet id="LS_1">
      <b:lane id="Lane_1">
        <b:flowNodeRef>Task_A</b:flowNodeRef>
      </b:lane>
    </b:laneSet>
    <b:startEvent id="Start_Msg">
      <b:messageEventDefinition id="MsgDef_1" messageRef="tns:Msg_Local" />
    </b:startEvent>
    <b:serviceTask id="Task_A">
      <b:dataInputAssociation id="DIA_1">
        <b:sourceRef>DataObj_1</b:sourceRef>
        <b:targetRef>Input_1</b:targetRef>
      </b:dataInputAssociation>
    </b:serviceTask>
    <b:dataObjectReference id="DataObj_1" />
    <b:dataInput id="Input_1" />
    <b:endEvent id="End_Err">
      <b:errorEventDefinition id="ErrDef_1" errorRef="Err_Local" />
    </b:endEvent>
    <b:operation id="Op_1">
      <b:inMessageRef>tns:Msg_Local</b:inMessageRef>
      <b:outMessageRef>foreign:Msg_Local</b:outMessageRef>
    </b:operation>
  </b:process>
</b:definitions>`;

    const remapped = remapBpmnTemplateIds(xml);
    const ids = new Set(collectDeclaredIds(remapped));

    // processRef, local QName messageRef, errorRef, and element refs all remapped
    const processRef = /processRef="([^"]+)"/.exec(remapped)?.[1];
    expect(processRef).toBeDefined();
    expect(ids.has(processRef!)).toBe(true);
    expect(processRef).not.toBe("Proc_1");

    const msgRef = /messageRef="([^"]+)"/.exec(remapped)?.[1];
    expect(msgRef).toMatch(/^tns:/);
    expect(ids.has(msgRef!.slice(4))).toBe(true);

    const errRef = /errorRef="([^"]+)"/.exec(remapped)?.[1];
    expect(errRef).toBeDefined();
    expect(ids.has(errRef!)).toBe(true);

    const flowNodeRef = /<b:flowNodeRef>([^<]+)<\/b:flowNodeRef>/.exec(
      remapped,
    )?.[1];
    expect(flowNodeRef).toBeDefined();
    expect(ids.has(flowNodeRef!)).toBe(true);

    const sourceRefText = /<b:sourceRef>([^<]+)<\/b:sourceRef>/.exec(
      remapped,
    )?.[1];
    const targetRefText = /<b:targetRef>([^<]+)<\/b:targetRef>/.exec(
      remapped,
    )?.[1];
    expect(ids.has(sourceRefText!)).toBe(true);
    expect(ids.has(targetRefText!)).toBe(true);

    // Local tns: inMessageRef remapped, foreign: outMessageRef preserved verbatim
    const inMsg = /<b:inMessageRef>([^<]+)<\/b:inMessageRef>/.exec(
      remapped,
    )?.[1];
    expect(inMsg).toBe(msgRef);
    expect(remapped).toContain(
      "<b:outMessageRef>foreign:Msg_Local</b:outMessageRef>",
    );
  });
});
